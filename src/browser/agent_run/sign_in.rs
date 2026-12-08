//! Signing in for the user (spec 15): the tools `sign_in`, `fill_code`, `fill_card` and
//! `list_sign_ins`, their questions, and the panel's "Sign-ins the agent can use".
//!
//! A fill is a page call: the page script finds the form (`loginForm`, `codeField`, `cardForm`:
//! the top frame or a same-origin frame only); the browser matches the tab's origin against the
//! saved entry (`agent::vault`), checks the site's level (`policy::check_sign_in`) and asks per
//! the entry's setting; then each field is focused and its value goes straight from the
//! credential store into the page: on Windows as real typing (`Input.insertText`), checked, and
//! through the page script (`fillSecret`) when that didn't take or there's no DevTools protocol
//! (macOS). The value is never in a tool result, a row, the log, the panel, or any other
//! webview; the strings holding it are wiped once sent.
//!
//! "Allow for this task" and setting an entry to Always ask Windows Hello or Touch ID first
//! (`vault::verify`, on its own thread; the answer comes back as `WorkerEvent::Verified`).

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{Answer, Browser};
use crate::{
    agent::{
        policy::{self, Approval, Decision},
        types::{ToolCall, ToolOutput},
        vault::{self, Field, Need, Scope, Use, Vault, What, verify::{self, Verified}},
        worker::WorkerEvent,
    },
    browser::{
        ProfileId, TabId, post_from_worker,
        tools::{Act, Done, Outcome, Stage, page_error, page_value},
    },
};

/// The tools this module runs.
pub(in crate::browser) fn vault_tool(name: &str) -> bool {
    matches!(name, "sign_in" | "fill_code" | "fill_card" | "list_sign_ins")
}

fn what_of(name: &str) -> What {
    match name {
        "fill_code" => What::Code,
        "fill_card" => What::Card,
        _ => What::SignIn,
    }
}

/// The panel's view, the open vault, and a verification under way.
pub(in crate::browser) struct VaultUi {
    vault: Option<Vault>,
    /// "Sign-ins the agent can use" is open (and its activity log).
    pub view: bool,
    activity: bool,
    error: String,
    notice: String,
    verifying: Option<Verifying>,
    /// A line under a sign-in question (Windows Hello said no), by its row.
    ask_note: Option<(u64, String)>,
    /// The question whose "Allow for this task" was just confirmed.
    verified_row: Option<u64>,
    next_req: u64,
    /// The task whose questions these are (the current one; spec 08).
    task: super::TaskId,
    /// Windows Hello or Touch ID; a stand-in in tests, which never show the real dialog.
    pub check: verify::Check,
}

impl Default for VaultUi {
    fn default() -> Self {
        VaultUi {
            vault: None,
            view: false,
            activity: false,
            error: String::new(),
            notice: String::new(),
            verifying: None,
            ask_note: None,
            verified_row: None,
            // AgentUi's first task.
            task: 1,
            next_req: 0,
            check: if cfg!(test) { |_, _| Verified::Unavailable } else { verify::system },
        }
    }
}

struct Verifying {
    req: u64,
    purpose: Purpose,
    /// The task that asked.
    task: super::TaskId,
}

/// One task's part of the sign-in state while it isn't current (spec 08): what the user
/// allowed for it, and its question's note and confirmation.
#[derive(Default, Debug)]
pub(in crate::browser) struct TaskVault {
    grants: vault::Grants,
    ask_note: Option<(u64, String)>,
    verified_row: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
enum Purpose {
    /// "Allow for this task" on a sign-in question.
    Ask { row: u64 },
    /// Setting an entry to Always.
    Always { id: String },
}

impl VaultUi {
    /// The vault, opened on first use (the profile's, with the system's credential store; in
    /// tests, nothing on disk and a map for secrets).
    pub(in crate::browser) fn vault(&mut self) -> &mut Vault {
        self.vault.get_or_insert_with(|| {
            let now = vault_now();
            if cfg!(test) {
                Vault::open(None, Box::new(vault::Memory::default()), now)
            } else {
                Vault::open(Some(&crate::session::user_data_dir()), Box::new(vault::System), now)
            }
        })
    }

    /// Trade the current task's part for another's, which becomes current as `task` (the
    /// vault opens only if there's something to swap).
    pub(in crate::browser) fn swap_task(&mut self, other: &mut TaskVault, task: super::TaskId) {
        if self.vault.is_some() || !other.grants.is_empty() {
            self.vault().swap_grants(&mut other.grants);
        }
        std::mem::swap(&mut self.ask_note, &mut other.ask_note);
        std::mem::swap(&mut self.verified_row, &mut other.verified_row);
        self.task = task;
    }

    /// The task Windows Hello or Touch ID is asking for, if it's about a question.
    fn verifying_task(&self, req: u64) -> Option<super::TaskId> {
        self.verifying.as_ref().filter(|v| v.req == req && matches!(v.purpose, Purpose::Ask { .. })).map(|v| v.task)
    }

    /// The task ended: its approvals end too.
    pub(in crate::browser) fn end_task(&mut self) {
        if let Some(v) = &mut self.vault {
            v.end_task();
        }
        self.ask_note = None;
        self.verified_row = None;
    }
}

/// What an answer to a sign-in or card question does.
#[derive(Debug, PartialEq)]
enum Answered {
    /// The usual path: run the call, or decline it.
    Pass,
    /// The question stays up (Windows Hello is already asking).
    Hold,
    /// Ask Windows Hello or Touch ID first, with this reason.
    Verify(String),
}

/// What a verification's answer does.
#[derive(Debug, PartialEq)]
enum After {
    /// Stale (a newer one, or its question is gone): nothing.
    Ignore,
    /// Confirmed: allow this question's call for the task.
    Approve(u64),
    /// Something to show (a note under the question, the panel's list).
    Changed,
}

fn yes(answer: Answer) -> bool {
    matches!(answer, Answer::Once | Answer::Task | Answer::Always)
}

/// A vault question's entry, origin, account and what it's for.
fn subject(a: &Approval) -> Option<(String, String, String, What)> {
    match a {
        Approval::SignIn { id, origin, username, code } => Some((id.clone(), origin.clone(), username.clone(), if *code { What::Code } else { What::SignIn })),
        Approval::Card { id, origin, card } => Some((id.clone(), origin.clone(), card.clone(), What::Card)),
        _ => None,
    }
}

impl VaultUi {
    fn verifying_ask(&self, row: u64) -> bool {
        self.verifying.as_ref().is_some_and(|v| v.task == self.task && v.purpose == Purpose::Ask { row })
    }

    /// The user answered question `row` about a saved sign-in or card.
    fn on_answer(&mut self, row: u64, approval: &Approval, answer: Answer, now: u64) -> Answered {
        let Some((id, origin, account, what)) = subject(approval) else { return Answered::Pass };
        if !yes(answer) {
            // No: whatever Windows Hello says now doesn't matter.
            if self.verifying_ask(row) {
                self.verifying = None;
            }
            self.ask_note = None;
            return Answered::Pass;
        }
        if self.verifying_ask(row) {
            return Answered::Hold;
        }
        match (what, answer) {
            (What::Card, _) => Answered::Pass,
            (_, Answer::Task) if self.verified_row == Some(row) => {
                self.verified_row = None;
                self.vault().grant(&id, Scope::Task, now);
                Answered::Pass
            }
            (_, Answer::Task) => {
                let site = policy::site_name(&origin);
                let who = if account.is_empty() { String::new() } else { format!(" as {account}") };
                Answered::Verify(format!("Let the agent sign in to {site}{who} for this task"))
            }
            _ => {
                self.vault().grant(&id, Scope::Once, now);
                Answered::Pass
            }
        }
    }

    /// A verification starts; its request number.
    fn begin_verify(&mut self, purpose: Purpose) -> u64 {
        self.next_req += 1;
        // A newer one replaces one still up; that one's answer is ignored.
        self.verifying = Some(Verifying { req: self.next_req, purpose, task: self.task });
        self.ask_note = None;
        self.error.clear();
        self.next_req
    }

    /// Windows Hello or Touch ID answered request `req`; `open` is the question up now.
    fn on_result(&mut self, req: u64, result: &Verified, open: Option<u64>, now: u64) -> After {
        if self.verifying.as_ref().is_none_or(|v| v.req != req) {
            return After::Ignore;
        }
        let purpose = self.verifying.take().expect("checked above").purpose;
        let name = verify::name();
        let why = match result {
            Verified::Yes => String::new(),
            Verified::Cancelled => format!("{name} didn't confirm it."),
            Verified::TimedOut => format!("{name} didn't answer in time."),
            Verified::Unavailable => format!("{name} isn't set up on this computer."),
            Verified::Failed(m) => format!("{name} didn't work: {}", policy::short(m, 120)),
        };
        match purpose {
            Purpose::Ask { row } if open != Some(row) => After::Ignore,
            Purpose::Ask { row } if *result == Verified::Yes => {
                self.verified_row = Some(row);
                After::Approve(row)
            }
            Purpose::Ask { row } => {
                let then = if *result == Verified::Unavailable { " Allow it just this once instead." } else { " Try again, or allow it just this once." };
                self.ask_note = Some((row, format!("{why}{then}")));
                After::Changed
            }
            Purpose::Always { id } => {
                self.error = if *result == Verified::Yes {
                    self.vault().set_policy(&id, Use::Always, true, now).err().unwrap_or_default()
                } else {
                    format!("{why} It still asks first.")
                };
                After::Changed
            }
        }
    }
}

fn vault_now() -> u64 {
    crate::agent::chats::now()
}

/// One field to fill, as the page script found it.
#[derive(Clone, Debug)]
struct Slot {
    r: String,
    field: Field,
    /// A <select> (a card's expiry): always through the page script.
    select: bool,
}

/// Where a fill is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::browser) enum Phase {
    Focus(usize),
    ConfirmFocus(usize),
    Insert(usize),
    Verify(usize),
    Script(usize),
    /// Finding the submit button again.
    Locate,
    ConfirmSubmit(SubmitMouse),
    SubmitSent(SubmitMouse),
    /// The submit click went out.
    Click,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::browser) enum SubmitMouse {
    Hover,
    Press,
    Release,
}

/// A fill under way. Nothing secret: which entry, which fields, how far.
#[derive(Clone, Debug)]
pub(in crate::browser) struct Fill {
    what: What,
    entry: String,
    origin: String,
    account: String,
    slots: Vec<Slot>,
    /// The submit button, when the call submits.
    submit: Option<String>,
    filled: Vec<&'static str>,
    token: String,
    dispatch: Value,
    submit_point: Value,
    pub(in crate::browser) phase: Phase,
}

impl Fill {
    pub(in crate::browser) fn may_have_written(&self) -> bool {
        matches!(self.phase, Phase::Insert(_) | Phase::Script(_) | Phase::Click
            | Phase::SubmitSent(SubmitMouse::Press | SubmitMouse::Release))
    }

    fn has(&self, f: Field) -> bool {
        self.slots.iter().any(|s| s.field == f)
    }
}

/// The page script call that fills a value: `fillSecret({ref, value})`. The value is only ever
/// in strings wiped when dropped.
fn secret_args(r: &str, value: &str, dispatch: &Value) -> Zeroizing<String> {
    let v = Zeroizing::new(serde_json::to_string(value).unwrap_or_default());
    Zeroizing::new(format!("{{\"ref\":{},\"value\":{},\"dispatch\":{dispatch}}}", json!(r), *v))
}

/// DevTools' `Input.insertText` parameters for a value.
fn insert_params(value: &str) -> Zeroizing<String> {
    let v = Zeroizing::new(serde_json::to_string(value).unwrap_or_default());
    Zeroizing::new(format!("{{\"text\":{}}}", *v))
}

/// What the model is told after a fill (never a value).
fn filled_text(fill: &Fill, submitted: bool) -> String {
    let site = policy::site_name(&fill.origin);
    match fill.what {
        What::SignIn => {
            let fields = match (fill.has(Field::Username), fill.has(Field::Password)) {
                (true, true) => "the username and password",
                (false, true) => "the password",
                _ => "the username",
            };
            let who = if fill.account.is_empty() { String::new() } else { format!(" as {}", fill.account) };
            let then = if submitted { " and submitted it" } else { "" };
            let next = if fill.has(Field::Password) {
                ""
            } else {
                " The page had no password field: when it asks for the password, call sign_in again."
            };
            let out = json!({ "ok": true, "filled": fill.filled, "submitted": submitted, "account": fill.account });
            format!("Signing in to {site}{who}: filled {fields} from the saved sign-in{then}. You never see the password; don't ask the user for it.{next} {out}")
        }
        What::Code => format!("Filled the 6-digit code for {} on {site}. {}", fill.account, json!({ "ok": true })),
        What::Card => format!(
            "Filled {} on {site} ({}). Check the order before placing it. {}",
            fill.account,
            fill.filled.join(", "),
            json!({ "ok": true, "card": fill.account })
        ),
    }
}

impl Browser {
    // ------------------------------------------------------------ the tools

    /// sign_in, fill_code, fill_card (page calls) or list_sign_ins.
    pub(in crate::browser) fn begin_vault_call(&mut self, call: ToolCall, row: u64, input: &Value, approved: Option<Approval>) -> bool {
        if call.name == "list_sign_ins" {
            // Sites the agent may not act on aren't listed.
            let rules = self.agent.grants.rules.clone();
            let usable = move |o: &str| !matches!(policy::level_for(o, &rules), Some(policy::Level::Blocked | policy::Level::Read));
            let text = self.agent.vault.vault().list_for_model(usable);
            let done = Done { output: ToolOutput::Text(text), text: None, detail: String::new(), undo: None };
            self.finish_call(&call.id, row, Outcome::Ok(done));
            return false;
        }
        let what = what_of(&call.name);
        self.begin_page(call, row, input, Act::Fill { what, approved })
    }

    /// The tab is ready: the site's level, then find the form.
    pub(in crate::browser) fn fill_start(&mut self, what: What) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let (tab, input) = (op.tab, op.call.input.clone().unwrap_or_default());
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        let origin = policy::origin_of(&url);
        if let Decision::Deny(m) = policy::check_sign_in(&origin, &self.agent.grants, self.agent.is_signin_tab(tab)) {
            self.vault_log(&origin, "", what, "refused", &m);
            return self.op_fail(&m);
        }
        match what {
            What::SignIn => self.op_script("loginForm", json!({}), Stage::Locate),
            What::Code => self.op_script("codeField", json!({ "ref": input["ref"] }), Stage::Locate),
            What::Card => self.op_script("cardForm", json!({}), Stage::Locate),
        }
    }

    /// The page script described the form: match the entry, pass the rules, then fill.
    pub(in crate::browser) fn fill_located(&mut self, what: What, approved: Option<Approval>, v: Value) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let (tab, input) = (op.tab, op.call.input.clone().unwrap_or_default());
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        let origin = policy::origin_of(&url);
        if v["ok"] != true {
            let err = page_error(&v);
            if v["crossOrigin"] == true {
                self.vault_log(&origin, "", what, "refused", &err);
            }
            return self.op_fail(&err);
        }
        // The browser knows the tab's origin; the page only confirms the form is in it.
        if vault::page_origin(v["origin"].as_str().unwrap_or_default()) != vault::page_origin(&url) {
            let m = "That form is in a frame from another site; saved sign-ins are only filled into the site itself. Ask the user to sign in with ask_user_to.";
            self.vault_log(&origin, "", what, "refused", m);
            return self.op_fail(m);
        }
        let now = vault_now();
        let profile = self.tab(tab).and_then(|t| t.profile);
        let picked = {
            let vault = self.agent.vault.vault();
            let username = input["username"].as_str();
            let entry = match what {
                What::SignIn => vault.pick(&url, username, profile),
                What::Code => vault.pick_code(&url),
                What::Card => vault.card().ok_or_else(|| "No card is saved for the agent. Ask the user to fill in the payment details with ask_user_to.".to_string()),
            };
            entry.map(|e| (e.id.clone(), e.username.clone()))
        };
        let (id, account) = match picked {
            Ok(p) => p,
            Err(m) => {
                self.vault_log(&origin, input["username"].as_str().unwrap_or_default(), what, "refused", &m);
                return self.op_fail(&m);
            }
        };
        // The fields.
        let slot = |x: &Value, field: Field| x["ref"].as_str().map(|r| Slot { r: r.to_string(), field, select: x["select"] == true });
        let mut slots: Vec<Slot> = Vec::new();
        match what {
            What::SignIn => {
                slots.extend(slot(&v["username"], Field::Username).filter(|_| !account.is_empty()));
                slots.extend(slot(&v["password"], Field::Password));
            }
            What::Code => slots.extend(slot(&v["code"], Field::Code)),
            What::Card => {
                for f in v["fields"].as_array().into_iter().flatten() {
                    if let Some(field) = Field::from_name(f["field"].as_str().unwrap_or_default()) {
                        slots.extend(slot(f, field));
                    }
                }
            }
        }
        if slots.is_empty() {
            let m = match what {
                What::SignIn => "The saved sign-in has no username, and this page asks only for one. Ask the user to sign in with ask_user_to.",
                What::Code => "There's no code field on this page.",
                What::Card => "There's no card form on this page.",
            };
            return self.op_fail(m);
        }
        // Ask, per the entry's setting (cards every time).
        let approval = match what {
            What::Card => Approval::Card { origin: origin.clone(), card: account.clone(), id: id.clone() },
            _ => Approval::SignIn { origin: origin.clone(), username: account.clone(), id: id.clone(), code: what == What::Code },
        };
        let need = self.agent.vault.vault().decide(&id, what, now);
        if need == Need::Ask && approved.as_ref() != Some(&approval) {
            let op = self.agent.t.op.take().expect("checked above");
            return self.agent_ask(op.call, op.row, approval, Some(tab));
        }
        let submit = (what == What::SignIn && input["submit"].as_bool().unwrap_or(true)).then(|| v["submit"]["ref"].as_str().map(str::to_string)).flatten();
        let site = policy::site_name(&origin);
        let row_text = match what {
            What::SignIn if account.is_empty() => format!("Signing in to {site}"),
            What::SignIn => format!("Signing in to {site} as {account}"),
            What::Code => format!("Filling the code for {site}"),
            What::Card => format!("Filling {account}"),
        };
        if let Some(row) = self.agent.t.op.as_ref().map(|o| o.row) {
            self.agent.set_row_text(row, row_text);
        }
        let fill = Fill { what, entry: id, origin, account, slots, submit, filled: Vec::new(), token: String::new(),
            dispatch: Value::Null, submit_point: Value::Null, phase: Phase::Focus(0) };
        self.fill_step(fill)
    }

    /// Run the fill's current phase.
    fn fill_step(&mut self, fill: Fill) -> bool {
        let Some(tab) = self.agent.t.op.as_ref().map(|o| o.tab) else { return false };
        let Some((url, view)) = self.tab(tab).map(|t| (t.url.clone(), t.view.clone())) else { return self.op_fail("The tab was closed.") };
        let Some(view) = view else { return self.op_fail("The tab isn't loaded.") };
        let slot = |i: usize| fill.slots[i].clone();
        // Before anything goes into the page: it's still the site the entry was matched to.
        if matches!(fill.phase, Phase::Focus(_) | Phase::ConfirmFocus(_) | Phase::Insert(_) | Phase::Script(_)) &&
            vault::page_origin(&url).as_deref() != Some(fill.origin.as_str()) {
            return self.fill_stopped(&fill, "The page went to another address before the sign-in was filled; nothing more was filled. Read the page, then call sign_in again if it still asks.");
        }
        match fill.phase {
            Phase::Focus(i) => {
                self.expect_agent_input(tab);
                self.page_eval(tab, "cursor", json!({ "ref": slot(i).r }));
                self.op_script("focusField", json!({ "ref": slot(i).r, "dispatch": true }), Stage::Fill(Box::new(fill)))
            }
            Phase::ConfirmFocus(_) | Phase::ConfirmSubmit(_) => {
                self.op_script("verifyDispatch", json!({ "dispatch": fill.dispatch, "native": cfg!(windows) }), Stage::Fill(Box::new(fill)))
            }
            Phase::Insert(i) => {
                let Some(value) = self.agent.vault.vault().value(&fill.entry, slot(i).field, vault_now()) else {
                    return self.fill_stopped(&fill, &format!("The saved sign-in has no {}.", slot(i).field.name()));
                };
                let req = self.agent.next_request();
                if view.cdp("Input.insertText", &insert_params(&value), req) {
                    self.op_wait(req, Stage::Fill(Box::new(fill)))
                } else {
                    self.fill_step(Fill { phase: Phase::Script(i), ..fill })
                }
            }
            Phase::Verify(i) => self.op_script("fieldState", json!({ "ref": slot(i).r }), Stage::Fill(Box::new(fill))),
            Phase::Script(i) => {
                let Some(value) = self.agent.vault.vault().value(&fill.entry, slot(i).field, vault_now()) else {
                    return self.fill_stopped(&fill, &format!("The saved sign-in has no {}.", slot(i).field.name()));
                };
                let js = Zeroizing::new(self.page_call_raw("fillSecret", &secret_args(&slot(i).r, &value, &fill.dispatch)));
                let req = self.agent.next_request();
                view.eval_request(&js, req);
                self.op_wait(req, Stage::Fill(Box::new(fill)))
            }
            Phase::Locate => {
                let r = fill.submit.clone().unwrap_or_default();
                self.op_script("locate", json!({ "ref": r, "watch": true, "dispatch": "click" }), Stage::Fill(Box::new(fill)))
            }
            Phase::Click | Phase::SubmitSent(_) => true,
        }
    }

    /// A step of the fill came back.
    pub(in crate::browser) fn fill_result(&mut self, mut fill: Fill, result: Result<String, String>) -> bool {
        let v = result.as_ref().map(|s| page_value(s)).unwrap_or(Value::Null);
        match fill.phase {
            Phase::Focus(i) => {
                if v["ok"] != true {
                    let m = format!("{} The sign-in form may have changed: read the page and call sign_in again.", page_error(&v));
                    return self.fill_stopped(&fill, &m);
                }
                fill.dispatch = v["dispatch"].clone();
                fill.phase = if fill.slots[i].select || !cfg!(windows) { Phase::Script(i) } else { Phase::ConfirmFocus(i) };
                self.fill_step(fill)
            }
            Phase::ConfirmFocus(i) if v["ok"] == true => self.fill_step(Fill { phase: Phase::Insert(i), ..fill }),
            Phase::ConfirmFocus(_) => self.fill_stopped(&fill, &page_error(&v)),
            // The protocol route failed: the page script may still manage.
            Phase::Insert(i) if result.is_err() => self.fill_step(Fill { phase: Phase::Script(i), ..fill }),
            Phase::Insert(i) => self.fill_step(Fill { phase: Phase::Verify(i), ..fill }),
            Phase::Verify(i) => {
                let want = self.agent.vault.vault().value(&fill.entry, fill.slots[i].field, vault_now()).map_or(0, |s| s.encode_utf16().count());
                if v["ok"] == true && v["length"].as_u64() == Some(want as u64) {
                    self.fill_next(fill, i)
                } else {
                    // The page didn't take the typing as is (a mask, a framework): set it.
                    self.fill_step(Fill { phase: Phase::Script(i), ..fill })
                }
            }
            Phase::Script(i) => {
                if v["ok"] != true {
                    let m = if result.is_err() { "The page couldn't take the saved value.".to_string() } else { page_error(&v) };
                    return self.fill_stopped(&fill, &m);
                }
                self.fill_next(fill, i)
            }
            Phase::Locate => {
                if v["ok"] != true {
                    // The fields are in; only the button is missing.
                    return self.fill_finish(fill, false, Some(page_error(&v)));
                }
                fill.token = v["token"].as_str().unwrap_or_default().to_string();
                fill.dispatch = v["dispatch"].clone();
                if cfg!(windows) {
                    fill.submit_point = json!({ "x": v["x"], "y": v["y"] });
                    self.fill_step(Fill { phase: Phase::ConfirmSubmit(SubmitMouse::Hover), ..fill })
                } else {
                    fill.phase = Phase::Click;
                    let r = fill.submit.clone().unwrap_or_default();
                    self.op_script("click", json!({ "ref": r, "dispatch": fill.dispatch }), Stage::Fill(Box::new(fill)))
                }
            }
            Phase::ConfirmSubmit(step) => {
                let Some(tab) = self.agent.t.op.as_ref().map(|o| o.tab) else { return false };
                if v["ok"] != true {
                    if matches!(step, SubmitMouse::Release) {
                        return self.op_lost(&page_error(&v));
                    }
                    return self.fill_finish(fill, false, Some(page_error(&v)));
                }
                let Some(view) = self.tab(tab).and_then(|t| t.view.clone()) else { return self.op_fail("The tab isn't loaded.") };
                let (kind, button, clicks) = match step {
                    SubmitMouse::Hover => ("mouseMoved", "none", 0),
                    SubmitMouse::Press => ("mousePressed", "left", 1),
                    SubmitMouse::Release => ("mouseReleased", "left", 1),
                };
                let event = json!({ "type": kind, "x": fill.submit_point["x"], "y": fill.submit_point["y"],
                    "button": button, "clickCount": clicks });
                let req = self.agent.next_request();
                view.cdp("Input.dispatchMouseEvent", &event.to_string(), req);
                self.op_wait(req, Stage::Fill(Box::new(Fill { phase: Phase::SubmitSent(step), ..fill })))
            }
            Phase::SubmitSent(step) => {
                if let Err(error) = result {
                    if matches!(step, SubmitMouse::Press | SubmitMouse::Release) {
                        return self.op_lost(&error);
                    }
                    return self.fill_finish(fill, false, Some(error));
                }
                let next = match step {
                    SubmitMouse::Hover => SubmitMouse::Press,
                    SubmitMouse::Press => SubmitMouse::Release,
                    SubmitMouse::Release => return self.fill_finish(fill, true, None),
                };
                self.fill_step(Fill { phase: Phase::ConfirmSubmit(next), ..fill })
            }
            Phase::Click if v["ok"] == true => self.fill_finish(fill, true, None),
            Phase::Click => self.fill_finish(fill, false, Some(page_error(&v))),
        }
    }

    pub(in crate::browser) fn cancel_fill_pointer(&self, tab: crate::browser::TabId, fill: &Fill) {
        if matches!(fill.phase, Phase::SubmitSent(SubmitMouse::Press | SubmitMouse::Release) | Phase::ConfirmSubmit(SubmitMouse::Release)) {
            if let Some(view) = self.tab(tab).and_then(|t| t.view.as_ref()) {
                let release = json!({ "type": "mouseReleased", "x": -1, "y": -1, "button": "left", "clickCount": 0 });
                view.cdp("Input.dispatchMouseEvent", &release.to_string(), 0);
            }
        }
    }

    /// Field `i` is in: the next one, or done.
    fn fill_next(&mut self, mut fill: Fill, i: usize) -> bool {
        fill.filled.push(fill.slots[i].field.name());
        if i + 1 < fill.slots.len() {
            fill.phase = Phase::Focus(i + 1);
            return self.fill_step(fill);
        }
        // Every field is in: that's the use the log records.
        let now = vault_now();
        let password = fill.has(Field::Password) || fill.what != What::SignIn;
        self.agent.vault.vault().filled(&fill.entry, fill.what, password, now);
        self.vault_log(&fill.origin, &fill.account, fill.what, "filled", "");
        if let Some(tab) = self.agent.t.op.as_ref().map(|o| o.tab) {
            self.page_eval(tab, "cursorDone", json!({ "ok": true }));
        }
        if fill.submit.is_some() {
            fill.phase = Phase::Locate;
            return self.fill_step(fill);
        }
        self.fill_finish(fill, false, None)
    }

    /// The fill is done (and submitted, or not): say so, then what changed on the page.
    fn fill_finish(&mut self, fill: Fill, submitted: bool, submit_error: Option<String>) -> bool {
        let site = policy::site_name(&fill.origin);
        let row = match fill.what {
            What::SignIn if fill.has(Field::Password) && fill.account.is_empty() => format!("Signed in to {site}"),
            What::SignIn if fill.has(Field::Password) => format!("Signed in to {site} as {}", fill.account),
            What::SignIn => format!("Filled the username for {site}"),
            What::Code => format!("Filled the code for {site}"),
            What::Card => format!("Filled {}", fill.account),
        };
        let mut text = filled_text(&fill, submitted);
        if let Some(e) = submit_error {
            text.push_str(&format!(" It couldn't press the sign-in button ({e}); find and click it."));
        }
        if submitted {
            // A navigation may follow: wait for it, then say what changed.
            return self.settle(text, Some(row), fill.token);
        }
        if let Some(r) = self.agent.t.op.as_ref().map(|o| o.row) {
            self.agent.done_text_set(r, row);
        }
        self.op_done(ToolOutput::Text(text), None)
    }

    /// Something stopped the fill part way: say what was filled (never a value).
    fn fill_stopped(&mut self, fill: &Fill, why: &str) -> bool {
        if let Some(tab) = self.agent.t.op.as_ref().map(|o| o.tab) {
            self.page_eval(tab, "cursorDone", json!({ "ok": false }));
        }
        let done = if fill.filled.is_empty() { String::new() } else { format!(" Filled so far: {}.", fill.filled.join(", ")) };
        self.op_fail(&format!("{why}{done}"))
    }

    /// A tab started loading a new page: a fill under way there stops before its next value.
    pub(in crate::browser) fn fill_navigating(&mut self, id: TabId) {
        let fill = match &self.agent.t.op {
            Some(op) if op.tab == id => match &op.stage {
                Stage::Fill(f) if !matches!(f.phase, Phase::Locate | Phase::Click) => Some((**f).clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(f) = fill {
            self.fill_stopped(&f, "The page went to another address while the sign-in was being filled; nothing more was filled. Read the page, then call sign_in again if it still asks.");
            self.agent.kick.insert(self.agent.t.id);
        }
    }

    // ------------------------------------------------------------ questions

    /// The question for a sign-in or a card, with a note if Windows Hello said no.
    pub(in crate::browser) fn vault_ask_json(&self, ask: &super::Ask) -> Option<Value> {
        let tab = ask.tab.map(|t| self.tab_json(t));
        let verifying = self.agent.vault.verifying_ask(ask.row);
        let note = self.agent.vault.ask_note.as_ref().filter(|(r, _)| *r == ask.row).map(|(_, n)| n.clone()).unwrap_or_default();
        let (context, warning) = crate::agent::screen::goal_lines(&self.agent.t.watch.goal, self.agent.t.watch.flagged_on.as_deref());
        let base = |title: String, body: &str, buttons: Value, warn: bool| {
            json!({
                "kind": "ask", "id": ask.row, "title": title, "body": body, "buttons": buttons, "no": "No",
                "more": null, "warn": warn, "url": "", "items": [], "preview": "", "context": context, "warning": warning,
                "tab": tab, "note": note, "verifying": verifying.then(verify::name),
            })
        };
        match &ask.approval {
            Approval::SignIn { origin, username, code, .. } => {
                let site = policy::site_name(origin);
                let who = if username.is_empty() { String::new() } else { format!(" as {username}") };
                let (title, body) = if *code {
                    (format!("Fill a sign-in code for {site}{who}?"), "The agent fills a 6-digit code from the saved key; it can't see it.")
                } else {
                    (format!("Sign in to {site}{who}?"), "The agent fills the saved password; it can't see it.")
                };
                let buttons = json!([{ "answer": "task", "label": "Allow for this task" }, { "answer": "once", "label": "Just this once" }]);
                Some(base(title, body, buttons, false))
            }
            Approval::Card { origin, card, .. } => {
                let title = format!("Fill {card} on {}?", policy::site_name(origin));
                let body = "The agent fills the card's details; it can't see them. It asks every time.";
                Some(base(title, body, json!([{ "answer": "once", "label": "Fill it" }]), true))
            }
            _ => None,
        }
    }

    /// An answer to a sign-in or card question, before the usual path. True if it's handled
    /// here (the question stays up: Windows Hello is asking, or said no).
    pub(in crate::browser) fn vault_answer(&mut self, row: u64, answer: Answer) -> bool {
        let Some(approval) = self.agent.t.ask.as_ref().filter(|a| a.row == row).map(|a| a.approval.clone()) else { return false };
        let Some((_, origin, account, what)) = subject(&approval) else { return false };
        let step = self.agent.vault.on_answer(row, &approval, answer, vault_now());
        if !yes(answer) {
            self.vault_log(&origin, &account, what, "declined", "");
        }
        match step {
            Answered::Pass => false,
            Answered::Hold => true,
            Answered::Verify(reason) => {
                self.start_verify(Purpose::Ask { row }, reason);
                true
            }
        }
    }

    fn start_verify(&mut self, purpose: Purpose, reason: String) {
        let req = self.agent.vault.begin_verify(purpose);
        let check = self.agent.vault.check;
        verify::spawn(check, reason, self.host.window_handle(), verify::TIMEOUT, move |result| post_from_worker(WorkerEvent::Verified { req, result }));
        self.agent_changed();
    }

    /// Windows Hello or Touch ID answered.
    pub(in crate::browser) fn on_verified(&mut self, req: u64, result: Verified) {
        // It's about a question: answer it in the task that asked, which may not be in front.
        match self.agent.vault.verifying_task(req) {
            Some(task) if task != self.agent.t.id => {
                let r = result.clone();
                if self.with_task(task, |b| b.verified_here(req, r)).is_none() {
                    // That task is gone: nothing to approve.
                    self.agent.vault.on_result(req, &result, None, vault_now());
                    self.agent_changed();
                }
            }
            _ => self.verified_here(req, result),
        }
    }

    fn verified_here(&mut self, req: u64, result: Verified) {
        let open = self.agent.t.ask.as_ref().map(|a| a.row);
        match self.agent.vault.on_result(req, &result, open, vault_now()) {
            After::Ignore => {}
            After::Approve(row) => self.approve(row, Answer::Task),
            After::Changed => self.agent_changed(),
        }
    }

    // ------------------------------------------------------------ the panel

    /// "Sign-ins the agent can use", while it's open: no secrets, ever.
    pub(in crate::browser) fn vault_json(&self) -> Value {
        let ui = &self.agent.vault;
        if !ui.view {
            return Value::Null;
        }
        let now = vault_now();
        let verifying = ui.verifying.as_ref().and_then(|v| match &v.purpose {
            Purpose::Always { id } => Some(id.clone()),
            Purpose::Ask { .. } => None,
        });
        let vault = ui.vault.as_ref();
        let supported = self.profile_support().profiles;
        let profiles: Vec<Value> = self.profiles.iter()
            .filter(|p| supported && !p.temporary)
            .map(|p| json!({ "id": p.id, "name": p.name }))
            .collect();
        json!({
            "entries": vault.map_or(json!([]), |v| v.panel_json(now)),
            "profiles": profiles,
            "activity": ui.activity.then(|| vault.map_or(json!([]), |v| v.activity_json(now))),
            "error": ui.error,
            "notice": ui.notice,
            "verifying": verifying,
            "verifier": verify::name(),
        })
    }

    /// The panel's messages about saved sign-ins. True if it was one.
    pub(in crate::browser) fn on_vault_message(&mut self, cmd: &str, msg: &Value) -> bool {
        let text = |k: &str| msg[k].as_str().unwrap_or_default();
        let now = vault_now();
        let ui = &mut self.agent.vault;
        match cmd {
            "vaultOpen" => {
                ui.vault();
                ui.view = true;
                ui.activity = false;
                ui.error.clear();
                ui.notice.clear();
            }
            "vaultClose" => ui.view = false,
            "vaultActivity" => ui.activity = msg["on"] == true,
            "vaultAdd" => {
                let r = ui.vault().add_login(text("site"), text("username"), text("password"), text("totp"), now);
                (ui.error, ui.notice) = match r {
                    Ok(_) => (String::new(), "Saved.".into()),
                    Err(e) => (e, String::new()),
                };
            }
            "vaultAddCard" => {
                let r = ui.vault().add_card(text("number"), text("expiry"), text("cvc"), text("name"), now);
                (ui.error, ui.notice) = match r {
                    Ok(_) => (String::new(), "Saved.".into()),
                    Err(e) => (e, String::new()),
                };
            }
            "vaultImport" => {
                (ui.error, ui.notice) = match ui.vault().import(text("text"), now) {
                    Ok(n) => (String::new(), n),
                    Err(e) => (e, String::new()),
                };
            }
            "vaultRemove" => {
                ui.vault().remove(text("id"));
                ui.notice.clear();
            }
            "vaultProfile" => {
                let profile = match msg.get("profile") {
                    Some(Value::Null) => Ok(None),
                    Some(value) => value.as_u64().and_then(|id| ProfileId::try_from(id).ok())
                        .filter(|&id| self.host.profile_support().profiles && self.profiles.get(id).is_some_and(|p| !p.temporary))
                        .map(Some).ok_or("Choose a saved browser profile."),
                    None => Err("Choose a saved browser profile."),
                };
                ui.error = profile.map_err(str::to_string)
                    .and_then(|p| ui.vault().set_profile(text("id"), p)).err().unwrap_or_default();
                ui.notice.clear();
            }
            "vaultPolicy" => {
                let id = text("id").to_string();
                let Some(policy) = Use::from_name(text("policy")) else { return true };
                ui.notice.clear();
                if ui.vault().needs_verify(&id, policy) {
                    let what = ui.vault().entry(&id).map(|e| format!("{} as {}", e.site, e.username)).unwrap_or_default();
                    self.start_verify(Purpose::Always { id }, format!("Let the agent sign in to {what} without asking"));
                    return true;
                }
                ui.error = ui.vault().set_policy(&id, policy, false, now).err().unwrap_or_default();
            }
            _ => return false,
        }
        self.agent_changed();
        true
    }

    /// Log a fill, a refusal or a "no", with the task it was for.
    fn vault_log(&mut self, origin: &str, account: &str, what: What, outcome: &str, why: &str) {
        let task = self.agent.t.chat.title.clone();
        let site = if origin.is_empty() { "this page".to_string() } else { policy::site_name(origin) };
        self.agent.vault.vault().record(&site, account, &task, what, outcome, why, vault_now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{Item, ToolResult};

    const PW: &str = "hunter2-TOOL-SECRET";

    fn fill(what: What, fields: &[Field], account: &str) -> Fill {
        Fill {
            what,
            entry: "e1".into(),
            origin: "https://github.com".into(),
            account: account.into(),
            slots: fields.iter().map(|&f| Slot { r: "e1".into(), field: f, select: false }).collect(),
            submit: None,
            filled: fields.iter().map(|f| f.name()).collect(),
            token: String::new(),
            dispatch: Value::Null,
            submit_point: Value::Null,
            phase: Phase::Click,
        }
    }

    #[test]
    fn what_the_model_is_told_has_no_secret_and_serialises_without_it() {
        let text = filled_text(&fill(What::SignIn, &[Field::Username, Field::Password], "octo-me"), true);
        assert!(text.starts_with("Signing in to github.com as octo-me: filled the username and password from the saved sign-in and submitted it."), "{text}");
        assert!(text.ends_with(r#"{"account":"octo-me","filled":["username","password"],"ok":true,"submitted":true}"#), "{text}");
        let two_step = filled_text(&fill(What::SignIn, &[Field::Username], "octo-me"), false);
        assert!(two_step.contains("call sign_in again"), "{two_step}");
        let card = filled_text(&fill(What::Card, &[Field::CardNumber, Field::CardExp, Field::CardCsc], "Visa ·· 4242"), false);
        assert!(card.contains(r#"{"card":"Visa ·· 4242","ok":true}"#) && card.contains("number, exp, csc"), "{card}");
        // As the providers get it (the request body) and as the chat is saved on disk.
        let mut chat = crate::agent::Chat::new(1, crate::agent::types::Provider::Anthropic, "m".into());
        chat.history.push(Item::ToolResults(vec![ToolResult { call_id: "c1".into(), output: ToolOutput::Text(text), is_error: false }]));
        let dir = std::env::temp_dir().join(format!("browser-test-sign-in-{}-{}", std::process::id(), crate::agent::chats::new_id()));
        let store = crate::agent::chats::ChatStore::new(dir.clone());
        store.save(&chat, 1).unwrap();
        let mut bodies = vec![
            crate::agent::anthropic::body("m", "", "", &[], &chat.history).to_string(),
            crate::agent::openai::body("m", "", &[], &chat.history).to_string(),
        ];
        bodies.extend(std::fs::read_dir(&dir).unwrap().filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bodies.len(), 4, "both requests, the chat and the index");
        assert!(bodies.iter().filter(|b| b.contains("octo-me")).count() >= 3, "the result is in them");
        for b in bodies {
            assert!(!b.contains(PW), "{b}");
        }
    }

    #[test]
    fn secret_strings_are_escaped_json() {
        let tricky = "pa\"ss\\word</script>\u{2028}é";
        let args: Value = serde_json::from_str(&secret_args("e7", tricky, &Value::Null)).unwrap();
        assert_eq!((args["ref"].as_str(), args["value"].as_str()), (Some("e7"), Some(tricky)));
        let params: Value = serde_json::from_str(&insert_params(tricky)).unwrap();
        assert_eq!(params["text"].as_str(), Some(tricky));
    }

    fn sign_in_question(ui: &mut VaultUi) -> (String, Approval) {
        let id = ui.vault().add_login("github.com", "octo-me", PW, "", 1).unwrap();
        (id.clone(), Approval::SignIn { origin: "https://github.com".into(), username: "octo-me".into(), id, code: false })
    }

    #[test]
    fn allow_for_this_task_waits_for_windows_hello() {
        let mut ui = VaultUi::default();
        let (id, q) = sign_in_question(&mut ui);
        let v = |ui: &mut VaultUi| ui.vault().decide(&id, What::SignIn, 10);
        // "Allow for this task": Windows Hello first; the question stays up meanwhile.
        assert_eq!(ui.on_answer(7, &q, Answer::Task, 10), Answered::Verify("Let the agent sign in to github.com as octo-me for this task".into()));
        let req = ui.begin_verify(Purpose::Ask { row: 7 });
        assert_eq!(ui.on_answer(7, &q, Answer::Task, 10), Answered::Hold, "a second click waits for the same dialog");
        assert_eq!(ui.on_answer(7, &q, Answer::Once, 10), Answered::Hold);
        assert_eq!(v(&mut ui), Need::Ask, "nothing allowed yet");
        // Confirmed: the question's call runs, allowed for the task.
        assert_eq!(ui.on_result(req, &Verified::Yes, Some(7), 10), After::Approve(7));
        assert_eq!(ui.on_answer(7, &q, Answer::Task, 10), Answered::Pass);
        assert_eq!(v(&mut ui), Need::Run);
        ui.end_task();
        assert_eq!(v(&mut ui), Need::Ask, "until the task ends");
    }

    #[test]
    fn a_cancelled_or_timed_out_verification_keeps_the_question_with_a_note() {
        let mut ui = VaultUi::default();
        let (id, q) = sign_in_question(&mut ui);
        for (result, note) in [
            (Verified::Cancelled, "Windows Hello didn't confirm it. Try again, or allow it just this once."),
            (Verified::TimedOut, "Windows Hello didn't answer in time. Try again, or allow it just this once."),
            (Verified::Unavailable, "Windows Hello isn't set up on this computer. Allow it just this once instead."),
            (Verified::Failed("busy".into()), "Windows Hello didn't work: busy Try again, or allow it just this once."),
        ] {
            let req = ui.begin_verify(Purpose::Ask { row: 7 });
            assert_eq!(ui.on_result(req, &result, Some(7), 10), After::Changed);
            let note = if cfg!(target_os = "macos") { note.replace("Windows Hello", "Touch ID") } else { note.to_string() };
            assert_eq!(ui.ask_note, Some((7, note)));
            assert_eq!(ui.vault().decide(&id, What::SignIn, 10), Need::Ask, "nothing was allowed");
            assert!(ui.verified_row.is_none());
        }
        // "Just this once" after that: no verification, one sign-in.
        assert_eq!(ui.on_answer(7, &q, Answer::Once, 10), Answered::Pass);
        assert_eq!(ui.vault().decide(&id, What::SignIn, 10), Need::Run);
    }

    #[test]
    fn a_verification_and_its_note_belong_to_the_task_that_asked() {
        // Two tasks (spec 08), each with a sign-in question that happens to be row 7.
        let mut ui = VaultUi::default();
        let (_, q) = sign_in_question(&mut ui);
        let mut other = TaskVault::default();
        assert_eq!(ui.on_answer(7, &q, Answer::Task, 10), Answered::Verify("Let the agent sign in to github.com as octo-me for this task".into()));
        ui.begin_verify(Purpose::Ask { row: 7 });
        ui.swap_task(&mut other, 2);
        assert!(!ui.verifying_ask(7), "task 2's row 7 isn't the question Windows Hello is asking about");
        assert!(matches!(ui.on_answer(7, &q, Answer::Task, 10), Answered::Verify(_)), "so its answer isn't held");
        ui.ask_note = Some((7, "task 2's note".into()));
        ui.swap_task(&mut other, 1);
        assert!(ui.verifying_ask(7));
        assert_eq!(ui.ask_note, None, "task 2's note stays with task 2");
        ui.swap_task(&mut other, 2);
        assert_eq!(ui.ask_note, Some((7, "task 2's note".into())));
    }

    #[test]
    fn the_first_task_is_task_1() {
        assert_eq!(VaultUi::default().task, 1, "AgentUi's first task is 1");
    }

    #[test]
    fn stale_answers_are_ignored() {
        let mut ui = VaultUi::default();
        let (id, q) = sign_in_question(&mut ui);
        // The task was stopped (the question is gone) before Windows Hello answered.
        let req = ui.begin_verify(Purpose::Ask { row: 7 });
        assert_eq!(ui.on_result(req, &Verified::Yes, None, 10), After::Ignore);
        assert_eq!(ui.on_result(req, &Verified::Yes, Some(7), 10), After::Ignore, "answered once only");
        // A newer verification replaces an older one.
        let old = ui.begin_verify(Purpose::Ask { row: 7 });
        let new = ui.begin_verify(Purpose::Ask { row: 8 });
        assert_eq!(ui.on_result(old, &Verified::Yes, Some(8), 10), After::Ignore);
        // "No" while the dialog is up: declined, and its answer counts for nothing.
        assert_eq!(ui.on_answer(8, &q, Answer::No, 10), Answered::Pass);
        assert_eq!(ui.on_result(new, &Verified::Yes, Some(8), 10), After::Ignore);
        assert_eq!(ui.vault().decide(&id, What::SignIn, 10), Need::Ask);
    }

    #[test]
    fn cards_never_need_verification_and_always_ask() {
        let mut ui = VaultUi::default();
        let id = ui.vault().add_card("4242424242424242", "01/30", "123", "A", 1).unwrap();
        let q = Approval::Card { origin: "https://shop.example".into(), card: "Visa ·· 4242".into(), id: id.clone() };
        assert_eq!(ui.on_answer(3, &q, Answer::Once, 10), Answered::Pass);
        assert_eq!(ui.on_answer(3, &q, Answer::Task, 10), Answered::Pass);
        assert_eq!(ui.vault().decide(&id, What::Card, 10), Need::Ask);
        // Not a vault question: the usual path.
        let other = Approval::Url { url: "https://x.example".into() };
        assert_eq!(ui.on_answer(3, &other, Answer::Task, 10), Answered::Pass);
    }

    #[test]
    fn setting_always_needs_verification_and_a_no_leaves_it_asking() {
        let mut ui = VaultUi::default();
        let (id, _) = sign_in_question(&mut ui);
        let req = ui.begin_verify(Purpose::Always { id: id.clone() });
        assert_eq!(ui.on_result(req, &Verified::Cancelled, None, 10), After::Changed);
        assert_eq!(ui.vault().entry(&id).unwrap().policy, Use::Ask);
        assert!(ui.error.ends_with("It still asks first."), "{}", ui.error);
        let req = ui.begin_verify(Purpose::Always { id: id.clone() });
        assert_eq!(ui.error, "", "a new try clears it");
        assert_eq!(ui.on_result(req, &Verified::Yes, None, 10), After::Changed);
        assert_eq!(ui.vault().entry(&id).unwrap().policy, Use::Always);
        assert_eq!(ui.vault().decide(&id, What::SignIn, 10), Need::Run);
    }

    #[test]
    fn tests_never_show_the_real_dialog() {
        assert_eq!((VaultUi::default().check)("x", 0), Verified::Unavailable);
    }

    #[test]
    fn the_tools_are_ours() {
        for t in ["sign_in", "fill_code", "fill_card", "list_sign_ins"] {
            assert!(vault_tool(t), "{t}");
            assert!(crate::actions::find(t).is_some_and(|a| a.tool), "{t}");
        }
        assert!(!vault_tool("type_text"));
        assert_eq!((what_of("sign_in"), what_of("fill_code"), what_of("fill_card")), (What::SignIn, What::Code, What::Card));
    }
}
