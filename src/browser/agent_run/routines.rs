//! Routines in the browser (spec 19). A routine's run is a background task (08) with
//! `Origin::Routine(id)`, unattended: it works in agent tabs of its own, gets only the user's
//! site levels plus what they allowed for this routine, and any question waits for the user
//! as Needs attention (closed as "Skipped: needed you" after 12 hours). Each routine keeps one
//! chat; a run starts a fresh conversation in it, after a time heading, with the routine's
//! notes. Page triggers are checked in a hidden agent tab by a small script, never by the model.
//!
//! The timer (`TIMER_ROUTINES`) ticks once a minute while any routine is active. What needs no
//! browser (schedules, what's due, notes) is `agent::routines`.

use std::{
    collections::{BTreeSet, HashSet},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{AgentTab, AgentUi, Answer, Ask, Phase, tasks::{End, MAX_AGENT_TABS, Origin, Task, TaskId}};
use crate::{
    agent::{
        Chat, RowKind, chats,
        policy::{self, Approval},
        routines::{self, Draft, Due, LocalZone, Notes, Outcome, Report, Routines, Schedule, Trigger, Zone},
        types::{Provider, ToolOutput},
    },
    browser::{Browser, TabId, TimerId, log, now_secs, tools::{Done, Outcome as CallOutcome}},
    session,
};

pub(in crate::browser) const TIMER_ROUTINES: TimerId = 19;
const TICK_MS: u32 = 60_000;
/// A page check that hasn't answered by then failed.
const CHECK_TIMEOUT: Duration = Duration::from_secs(90);
/// Page checks' tabs belong to no task.
const CHECK_OWNER: TaskId = 0;
const NO_ROUTINES_HERE: &str = "A routine's run can't set up routines.";

/// A page check under way: its tab, and the script's request once the page loaded.
struct Check {
    id: String,
    tab: TabId,
    req: u64,
    deadline: Instant,
}

pub(in crate::browser) struct RoutinesUi {
    pub list: Routines,
    /// Where `routines.json` and the notes are (none in tests, which never touch the profile).
    store: bool,
    notes: Option<Notes>,
    checks: Vec<Check>,
    /// Routines whose run's end is already recorded (skipped, deleted).
    ended: HashSet<String>,
    /// Why the form's last save didn't go through, and how many did (the panel closes its form).
    error: String,
    saved: u64,
    timer: bool,
}

impl RoutinesUi {
    pub fn load() -> RoutinesUi {
        let store = !cfg!(test);
        let list = if store { session::load_routines().map(|t| Routines::from_json(&t)).unwrap_or_default() } else { Routines::default() };
        let notes = store.then(|| Notes::new(session::user_data_dir().join("memory").join("routines")));
        let mut r = RoutinesUi { list, store, notes, checks: Vec::new(), ended: HashSet::new(), error: String::new(), saved: 0, timer: false };
        r.list.settle(&LocalZone);
        r
    }

    pub fn save(&self) {
        if self.store {
            session::save_routines(&self.list.to_json());
        }
    }
}

impl AgentUi {
    /// The routine the current task runs for.
    pub(in crate::browser) fn routine_id(&self) -> Option<String> {
        match &self.t.origin {
            Origin::Routine(id) => Some(id.clone()),
            Origin::User | Origin::App { .. } => None,
        }
    }

    /// The busy task running routine `id`.
    fn routine_task(&self, id: &str) -> Option<TaskId> {
        self.tasks_iter().find(|t| t.busy() && matches!(&t.origin, Origin::Routine(r) if r == id)).map(|t| t.id)
    }

    /// Routine runs going now (they take the slots).
    fn routine_runs(&self) -> usize {
        self.tasks_iter().filter(|t| t.busy() && matches!(t.origin, Origin::Routine(_))).count()
    }

    /// Routines with a run or a page check going.
    fn routines_busy(&self) -> Vec<String> {
        let mut busy: Vec<String> = self
            .tasks_iter()
            .filter(|t| t.busy())
            .filter_map(|t| match &t.origin {
                Origin::Routine(id) => Some(id.clone()),
                Origin::User | Origin::App { .. } => None,
            })
            .collect();
        for c in &self.routines.checks {
            if !busy.contains(&c.id) {
                busy.push(c.id.clone());
            }
        }
        busy
    }

    /// A question waits for the user. In an unattended run nobody is there: its routine shows
    /// Needs attention with the question (kept in `routines.json`). Nothing is granted.
    pub(super) fn hold(&mut self, ask: Ask, question: &str, now: i64) {
        self.t.ask = Some(ask);
        self.t.phase = Phase::Asking;
        if let Some(id) = self.routine_id().filter(|_| self.t.unattended) {
            self.routines.list.needs(&id, question, now);
            self.routines.save();
        }
    }

    /// The user answered question `row` of the current task: the question, if it's this one.
    /// "Always for this routine" keeps the site with the routine.
    pub(super) fn take_answer(&mut self, row: u64, answer: Answer) -> Option<Ask> {
        if self.t.ask.as_ref().is_none_or(|a| a.row != row) {
            return None;
        }
        let ask = self.t.ask.take()?;
        self.t.phase = Phase::Acting;
        if let Some(id) = self.routine_id().filter(|_| self.t.unattended) {
            self.routines.list.answered(&id);
            if let (Answer::Routine, Approval::Site { origin }) = (answer, &ask.approval) {
                self.routines.list.grant(&id, origin);
            }
            self.routines.save();
        }
        Some(ask)
    }

    /// What a routine's run is allowed before anything is asked: the sites the user allowed
    /// for it (site levels are shared and apply anyway).
    fn run_grants(&self, id: &str) -> BTreeSet<String> {
        self.routines.list.get(id).map(|r| r.grants.iter().cloned().collect()).unwrap_or_default()
    }

    /// "Only when something's new" found nothing: this run's rows become one folded line.
    fn fold_quiet(&mut self, clock: &str) {
        let from = self.t.task_rows.min(self.t.chat.rows.len());
        let steps = self.t.chat.rows[from..].iter().filter(|r| matches!(r.kind, RowKind::Step { .. })).count();
        self.t.chat.rows.truncate(from);
        let detail = if steps == 1 { "1 step".to_string() } else { format!("{steps} steps") };
        self.add_row(RowKind::Quiet, format!("{clock} — nothing new"), detail);
    }

    /// The user wrote in a routine's chat between runs: that's their own follow-up.
    pub(super) fn attend(&mut self) {
        if !self.t.busy() && matches!(self.t.origin, Origin::Routine(_)) {
            self.t.origin = Origin::User;
            self.t.unattended = false;
            self.t.background = false;
        }
    }

    /// The model's `propose_routine`: a card in the transcript. Nothing is made until the user
    /// clicks Create. Returns what the model is told.
    fn propose(&mut self, input: &Value) -> Result<String, String> {
        if self.routine_id().is_some() {
            return Err(NO_ROUTINES_HERE.into());
        }
        let d = Draft::from_tool(input)?;
        self.draft_allowed(&d)?;
        let when = d.schedule.describe();
        self.add_row(RowKind::Proposal { routine: None, cancelled: false }, d.name.clone(), d.to_json().to_string());
        Ok(format!(
            "A card proposing the routine “{}” ({when}) is shown to the user. Nothing is set up until they click Create; they may change it first. Don't propose it again.",
            d.name
        ))
    }

    /// Whether a routine can be saved here: a page on a No access site can't be watched.
    fn draft_allowed(&self, d: &Draft) -> Result<(), String> {
        match &d.schedule {
            Schedule::Trigger(Trigger::Page { url, .. }) if self.grants.blocked(url) => Err(format!(
                "{} is set to No access for the agent, so a routine can't watch it. Change it in Site permissions first.",
                policy::site_name(&policy::origin_of(url))
            )),
            _ => Ok(()),
        }
    }

    /// Create on a proposal card (or Save in its form, with the user's changes).
    fn create_proposed(&mut self, row: u64, changed: Option<Draft>, now: i64, z: &dyn Zone) -> Result<String, String> {
        let gone = || "That proposal was already used or cancelled.".to_string();
        let i = self.t.chat.rows.iter().position(|r| r.id == row).ok_or_else(gone)?;
        let r = &self.t.chat.rows[i];
        if r.kind != (RowKind::Proposal { routine: None, cancelled: false }) {
            return Err(gone());
        }
        let d = match changed {
            Some(d) => d,
            None => Draft::from_json(&serde_json::from_str(&r.detail).unwrap_or(Value::Null))?,
        };
        self.draft_allowed(&d)?;
        let id = self.routines.list.add(d, now, z)?;
        self.t.chat.rows[i].kind = RowKind::Proposal { routine: Some(id.clone()), cancelled: false };
        self.t.chat_changed();
        self.dirty = true;
        self.routines.save();
        Ok(id)
    }

    fn cancel_proposed(&mut self, row: u64) {
        if let Some(r) = self.t.chat.rows.iter_mut().find(|r| r.id == row && r.kind == (RowKind::Proposal { routine: None, cancelled: false })) {
            r.kind = RowKind::Proposal { routine: None, cancelled: true };
            self.t.chat_changed();
            self.dirty = true;
        }
    }
}

/// How a routine's run ended, from its task.
fn run_outcome(end: End, report: Report, answer: Option<&str>, why: &str) -> Outcome {
    match end {
        End::Stopped => Outcome::Stopped,
        End::Failed => Outcome::Failed(why.to_string()),
        End::Partial => Outcome::Partial(why.to_string()),
        End::Completed => {
            let answer = answer.unwrap_or_default();
            if report == Report::Changes && routines::is_quiet(answer) {
                return Outcome::Quiet;
            }
            let first = answer.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
            Outcome::Reported(policy::short(first, 200))
        }
    }
}

/// A run tells the user (a notification) unless it found nothing new.
fn tells(o: &Outcome) -> bool {
    !matches!(o, Outcome::Quiet)
}

/// A routine's chat before a run: a fresh conversation (the earlier runs stay on screen, and
/// what they reported is in the notes), on the routine's provider and model.
fn reset_for_run(chat: &mut Chat, name: &str, provider: Provider, model: &str) {
    chat.history.clear();
    chat.summary = None;
    chat.open_calls.clear();
    chat.results.clear();
    chat.tools = None;
    chat.notes_sent.clear();
    chat.trim_here = false;
    chat.provider = provider;
    chat.model = model.to_string();
    chat.effort = None;
    chat.title = name.to_string();
}

impl Browser {
    /// At start: routines that were due while the browser was closed run once, on the first tick.
    pub(in crate::browser) fn routines_start(&mut self) {
        self.routines_timer();
    }

    /// The timer runs while any routine is active or a check is under way.
    fn routines_timer(&mut self) {
        let on = self.agent.routines.list.any_active() || !self.agent.routines.checks.is_empty();
        if on != self.agent.routines.timer {
            if on {
                self.host.set_timer(TIMER_ROUTINES, TICK_MS);
            } else {
                self.host.kill_timer(TIMER_ROUTINES);
            }
            self.agent.routines.timer = on;
        }
    }

    pub(in crate::browser) fn routines_tick(&mut self) {
        let now = now_secs() as i64;
        let z = LocalZone;
        // The zone or the clock may have changed, or the computer slept.
        self.agent.routines.list.settle(&z);
        // Questions unanswered for 12 hours: the run is closed as skipped.
        for id in self.agent.routines.list.expire(now) {
            if let Some(t) = self.agent.routine_task(&id) {
                self.agent.routines.ended.insert(id.clone());
                self.stop_task(t, routines::SKIPPED);
            }
        }
        // Page checks that never answered.
        let late: Vec<(String, TabId)> = self.agent.routines.checks.iter().filter(|c| Instant::now() >= c.deadline).map(|c| (c.id.clone(), c.tab)).collect();
        for (id, tab) in late {
            self.page_check_done(&id, tab, routines::PageCheck::Failed("The page didn't load.".into()), now);
        }
        let busy = self.agent.routines_busy();
        let busy: Vec<&str> = busy.iter().map(String::as_str).collect();
        let running = self.agent.routine_runs();
        let due = self.agent.routines.list.plan(now, &busy, running, &z);
        for (id, what) in &due {
            match what {
                Due::Run(trigger) => self.start_routine_run(id, trigger.clone()),
                Due::Check => self.start_page_check(id),
            }
        }
        self.agent.routines.save();
        self.agent.dirty = true;
        self.routines_timer();
    }

    /// Start routine `id`'s run: a background, unattended task in the routine's chat.
    fn start_routine_run(&mut self, id: &str, trigger: Option<String>) {
        let now = now_secs() as i64;
        let Some(r) = self.agent.routines.list.get(id).cloned() else { return };
        self.agent.ensure_creds();
        let Some(provider) = self.agent.settings.provider.filter(|_| !self.agent.needs_setup()) else {
            self.agent.routines.list.finished(id, Outcome::Failed("The agent isn't set up.".into()));
            return;
        };
        let model = if r.provider == provider.name() && !r.model.is_empty() { r.model.clone() } else { self.agent.settings.model_for(provider) };
        // Its chat: a task of this run that has it, else from disk, else a new one.
        let open = r.chat.and_then(|c| self.agent.by_chat(c));
        if open.and_then(|t| self.agent.task(t)).is_some_and(Task::busy) {
            return;
        }
        let task = match open {
            Some(t) => t,
            None => {
                let saved = r.chat.and_then(|c| self.agent.load_saved_chat(c));
                let chat = match saved {
                    Some(c) => self.agent.adopt(c).0,
                    None => Chat::new(chats::new_id(), provider, model.clone()),
                };
                self.agent.add_task(chat)
            }
        };
        let grants = self.agent.run_grants(id);
        let stamp = routines::when_label(now, i64::MAX / 4, &LocalZone);
        let notes = self.agent.routines.notes.as_ref().map(|n| n.read(id)).unwrap_or_default();
        let message = routines::run_message(&r, &notes, trigger.as_deref(), &stamp);
        let heading = match trigger.as_deref().filter(|t| !t.is_empty()) {
            Some(t) => format!("{stamp} · {t}"),
            None => stamp,
        };
        let space = self.space;
        let id_owned = id.to_string();
        self.with_task(task, |b| {
            let a = &mut b.agent;
            reset_for_run(&mut a.t.chat, &r.name, provider, &model);
            a.t.background = true;
            a.t.unattended = true;
            a.t.origin = Origin::Routine(id_owned);
            a.t.space = space;
            a.t.memory_hosts.clear();
            a.t.watch = Default::default();
            // Only what the user gave: their site levels (shared) and this routine's sites.
            a.grants.task_sites = grants;
            a.grants.seen.clear();
            a.grants.user_hosts.clear();
            a.grants.mcp_chat.clear();
            a.grants.uploads.clear();
            b.agent_start_as(&r.prompt, Some(&message), AgentTab::FromTab(None), Vec::new(), false);
            // The run's heading in place of the prompt (shown once, in the routine's form).
            let from = b.agent.t.task_rows;
            if let Some(row) = b.agent.t.chat.rows.iter_mut().skip(from).find(|r| r.kind == RowKind::User) {
                row.kind = RowKind::Note;
                row.text = heading;
            }
            b.agent.t.chat_changed();
        });
        let started = self.agent.task(task).is_some_and(Task::busy);
        let chat = self.agent.task(task).map(|t| t.chat.id);
        if let Some(r) = self.agent.routines.list.get_mut(id) {
            r.chat = chat.or(r.chat);
        }
        if !started {
            self.agent.routines.list.finished(id, Outcome::Failed("It couldn't start.".into()));
        }
        self.agent.prune_tasks();
        self.agent.dirty = true;
        self.ui_dirty = true;
    }

    /// The current task's run ended (`finish_run`). For a routine: its outcome, its notes, the
    /// folded line when nothing was new. Returns whether to tell the user.
    pub(super) fn routine_ended(&mut self) -> bool {
        let Some(id) = self.agent.routine_id() else { return true };
        if self.agent.routines.ended.remove(&id) {
            return false;
        }
        let Some(report) = self.agent.routines.list.get(&id).map(|r| r.report) else { return true };
        let from = self.agent.t.task_rows.min(self.agent.t.chat.rows.len());
        let answer = self.agent.t.chat.rows[from..].iter().rev().find(|r| r.kind == RowKind::Text).map(|r| r.text.clone());
        let outcome = run_outcome(self.agent.t.end, report, answer.as_deref(), &self.agent.t.end_reason);
        let now = now_secs() as i64;
        match &outcome {
            Outcome::Quiet => {
                let clock = routines::when_label(now, now, &LocalZone);
                self.agent.fold_quiet(clock.trim_start_matches("Today "));
            }
            Outcome::Reported(_) => {
                if let (Some(n), Some(a)) = (&self.agent.routines.notes, &answer) {
                    n.record(&id, &routines::when_label(now, i64::MAX / 4, &LocalZone), a);
                }
            }
            _ => {}
        }
        let tell = tells(&outcome);
        self.agent.routines.list.finished(&id, outcome);
        self.agent.routines.save();
        self.agent.dirty = true;
        tell
    }

    // ------------------------------------------------------------ page checks

    fn start_page_check(&mut self, id: &str) {
        let now = now_secs() as i64;
        let Some(Schedule::Trigger(Trigger::Page { url, .. })) = self.agent.routines.list.get(id).map(|r| r.schedule.clone()) else { return };
        if self.agent.grants.blocked(&url) {
            let q = format!("{} is set to No access for the agent, so this routine can't check it.", policy::site_name(&policy::origin_of(&url)));
            self.agent.routines.list.needs(id, &q, now);
            return;
        }
        if self.tabs.iter().filter(|t| t.owner.is_some()).count() >= MAX_AGENT_TABS {
            // Too many agent tabs now; the next check tries again.
            return;
        }
        let space = self.space;
        // In the main profile (16), with the user's usual sign-ins.
        let tab = self.open_agent_tab(url, CHECK_OWNER, space, None);
        self.agent.routines.checks.push(Check { id: id.to_string(), tab, req: 0, deadline: Instant::now() + CHECK_TIMEOUT });
        self.ui_dirty = true;
    }

    /// A tab loaded: a page check's page is read.
    pub(super) fn routine_check_loaded(&mut self, tab: TabId) {
        let Some(i) = self.agent.routines.checks.iter().position(|c| c.tab == tab && c.req == 0) else { return };
        let id = self.agent.routines.checks[i].id.clone();
        let watch = match self.agent.routines.list.get(&id).map(|r| r.schedule.clone()) {
            Some(Schedule::Trigger(Trigger::Page { watch, .. })) => watch,
            _ => String::new(),
        };
        let Some(view) = self.tab(tab).and_then(|t| t.view.clone()) else { return };
        let req = self.agent.next_request();
        view.eval_request(&routines::page_script(&watch), req);
        self.agent.routines.checks[i].req = req;
    }

    /// A script result no task is waiting for: a page check's, maybe.
    pub(super) fn routine_check_result(&mut self, req: u64, result: Result<String, String>) {
        let Some(c) = self.agent.routines.checks.iter().find(|c| c.req == req && req != 0) else { return };
        let (id, tab) = (c.id.clone(), c.tab);
        self.page_check_done(&id, tab, routines::page_result(result), now_secs() as i64);
        // A change starts its run now, if a slot is free.
        if self.agent.routines.list.get(&id).is_some_and(|r| r.fired.is_some()) {
            self.routines_tick();
        }
    }

    fn page_check_done(&mut self, id: &str, tab: TabId, check: routines::PageCheck, now: i64) {
        self.agent.routines.checks.retain(|c| c.tab != tab);
        if self.tab(tab).is_some() {
            self.remove_tab(tab, false);
        }
        if let Some(detail) = self.agent.routines.list.page_checked(id, check, now) {
            if let Some(r) = self.agent.routines.list.get_mut(id) {
                r.fired = Some(detail);
            }
        }
        if self.agent.routines.list.get(id).is_some_and(|r| r.attention.is_some()) {
            self.tell_routine(id);
        }
        self.agent.routines.save();
        self.agent.dirty = true;
        self.ui_dirty = true;
    }

    /// A routine with no run going needs the user (a page it watches failed or changed shape).
    fn tell_routine(&mut self, id: &str) {
        let Some(r) = self.agent.routines.list.get(id) else { return };
        let Some(q) = r.attention.as_ref().map(|a| a.question.clone()) else { return };
        if !self.host.window_active() || !self.agent.open {
            self.host.notify(&format!("{} needs attention", policy::short(&r.name, 60)), &q, CHECK_OWNER);
        }
    }

    /// "Pause routines" in the notification-area icon's menu (Windows; on macOS it's the
    /// panel's Pause all).
    #[cfg(windows)]
    pub(crate) fn routines_paused(&self) -> bool {
        self.agent.routines.list.paused_all
    }

    #[cfg(windows)]
    pub(crate) fn set_routines_paused(&mut self, on: bool) {
        self.agent.routines.list.paused_all = on;
        self.agent.routines.save();
        self.agent.dirty = true;
        self.ui_dirty = true;
        self.flush_ui_state();
    }

    // ------------------------------------------------------------ the panel

    pub(super) fn routines_json(&self) -> Value {
        let busy = self.agent.routines_busy();
        let busy: Vec<&str> = busy.iter().map(String::as_str).collect();
        let mut v = self.agent.routines.list.to_ui(now_secs() as i64, &LocalZone, &busy);
        v["error"] = json!(self.agent.routines.error);
        v["saved"] = json!(self.agent.routines.saved);
        v
    }

    pub(super) fn on_routine_message(&mut self, cmd: &str, msg: &Value) {
        let now = now_secs() as i64;
        let z = LocalZone;
        let id = msg["id"].as_str().unwrap_or_default().to_string();
        let row = msg["row"].as_u64();
        let r = &mut self.agent.routines;
        r.error.clear();
        match cmd {
            "routineSave" => {
                let result = Draft::from_json(&msg["draft"]).and_then(|d| {
                    self.agent.draft_allowed(&d)?;
                    match (row, id.is_empty()) {
                        (Some(row), _) => self.agent.create_proposed(row, Some(d), now, &z).map(|_| ()),
                        (None, true) => self.agent.routines.list.add(d, now, &z).map(|_| ()),
                        (None, false) => self.agent.routines.list.edit(&id, d, now, &z),
                    }
                });
                match result {
                    Ok(()) => self.agent.routines.saved += 1,
                    Err(e) => self.agent.routines.error = e,
                }
            }
            "routineCreate" => {
                if let Some(row) = row {
                    if let Err(e) = self.agent.create_proposed(row, None, now, &z) {
                        self.agent.routines.error = e;
                    }
                }
            }
            "routineCancel" => {
                if let Some(row) = row {
                    self.agent.cancel_proposed(row);
                }
            }
            "routineDelete" => {
                if let Some(t) = self.agent.routine_task(&id) {
                    self.agent.routines.ended.insert(id.clone());
                    self.stop_task(t, "Stopped: the routine was deleted.");
                }
                self.agent.routines.checks.retain(|c| c.id != id);
                if self.agent.routines.list.delete(&id) {
                    if let Some(n) = &self.agent.routines.notes {
                        n.delete(&id);
                    }
                }
            }
            "routinePause" => {
                if let Err(e) = self.agent.routines.list.set_paused(&id, msg["on"] == true, now, &z) {
                    self.agent.routines.error = e;
                }
            }
            "routinePauseAll" => self.agent.routines.list.paused_all = msg["on"] == true,
            "routineRun" => {
                self.agent.routines.list.run_now(&id, now);
                self.agent.routines.save();
                self.routines_timer();
                self.routines_tick();
            }
            "routineAtLogin" => {
                let on = msg["on"] == true;
                match crate::platform::set_start_at_login(on) {
                    Ok(()) => self.agent.routines.list.at_login = on,
                    Err(e) => self.agent.routines.error = e,
                }
            }
            // Its chat (and its question, if a run waits on the user).
            "routineOpen" => {
                let chat = self.agent.routines.list.get(&id).and_then(|r| r.chat);
                match self.agent.routine_task(&id) {
                    Some(t) => {
                        self.agent.focus_task(t);
                    }
                    None => {
                        // No run waits any more (the browser was restarted): the question is gone.
                        self.agent.routines.list.answered(&id);
                        if let Some(c) = chat {
                            self.agent.open_chat(c);
                        }
                    }
                }
            }
            other => log(&format!("unknown routine command: {other}")),
        }
        self.agent.routines.save();
        self.agent.dirty = true;
        self.ui_dirty = true;
        self.routines_timer();
    }

    /// The model's `propose_routine` (a tool call): a card, or why not.
    pub(in crate::browser) fn propose_routine(&mut self, input: &Value) -> CallOutcome {
        match self.agent.propose(input) {
            Ok(text) => {
                self.agent.dirty = true;
                CallOutcome::Ok(Done { output: ToolOutput::Text(text), text: None, detail: String::new(), undo: None })
            }
            Err(e) => CallOutcome::Failed(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::{
            Row,
            policy::{Grants, Level, Target},
            routines::{Fixed, Hm},
            types::ToolCall,
        },
        browser::agent_run::tests::agent,
    };

    fn draft(schedule: Schedule) -> Draft {
        Draft { name: "Replies needed".into(), prompt: "List unread email that needs a reply".into(), schedule, report: Report::Changes, provider: String::new(), model: String::new() }
    }

    fn add(a: &mut AgentUi) -> String {
        a.routines.list.add(draft(Schedule::Daily(Hm::parse("09:00").unwrap())), 0, &Fixed(0)).unwrap()
    }

    /// A running, unattended task for routine `id`, made current.
    fn run(a: &mut AgentUi, id: &str) -> TaskId {
        let t = a.add_task(Chat::new(chats::new_id(), Provider::Anthropic, "m".into()));
        let run = a.new_run();
        let task = a.task_mut(t).unwrap();
        task.origin = Origin::Routine(id.into());
        task.unattended = true;
        task.background = true;
        task.phase = Phase::Acting;
        task.run = run;
        assert!(a.switch(t));
        t
    }

    fn click() -> ToolCall {
        ToolCall { id: "call_7".into(), name: "click".into(), input: Ok(json!({ "ref": "e12" })) }
    }

    fn site_ask(row: u64) -> Ask {
        Ask { call: click(), row, approval: Approval::Site { origin: "https://mail.example".into() }, tab: Some(4) }
    }

    #[test]
    fn an_unattended_ask_needs_attention_and_resumes_with_the_same_call_after_yes() {
        let mut a = agent();
        let id = add(&mut a);
        run(&mut a, &id);
        let before = a.grants.task_sites.clone();
        a.hold(site_ask(9), "Let the agent click and type on mail.example?", 1000);
        assert_eq!(a.t.phase, Phase::Asking);
        assert_eq!(a.t.state(), "needs");
        let attention = a.routines.list.get(&id).unwrap().attention.clone().unwrap();
        assert_eq!((attention.question.as_str(), attention.since), ("Let the agent click and type on mail.example?", 1000));
        assert_eq!(a.grants.task_sites, before, "waiting grants nothing");
        // It's kept for a restart.
        assert!(a.routines.list.to_json().contains("Let the agent click and type on mail.example?"));
        // Another question's answer doesn't count.
        assert!(a.take_answer(8, Answer::Once).is_none());
        assert_eq!(a.t.phase, Phase::Asking);
        // Yes: the same call goes on, and the routine no longer needs attention.
        let ask = a.take_answer(9, Answer::Once).unwrap();
        assert_eq!((ask.call.id.as_str(), ask.call.name.as_str(), ask.call.input.clone().unwrap()), ("call_7", "click", json!({ "ref": "e12" })));
        assert_eq!(ask.approval, Approval::Site { origin: "https://mail.example".into() });
        assert_eq!(a.t.phase, Phase::Acting);
        assert_eq!(a.routines.list.get(&id).unwrap().attention, None);
        assert!(a.take_answer(9, Answer::Once).is_none(), "answered once");
    }

    #[test]
    fn always_for_this_routine_is_kept_for_its_runs_but_sensitive_steps_still_ask() {
        let mut a = agent();
        let id = add(&mut a);
        run(&mut a, &id);
        a.hold(site_ask(3), "q", 0);
        let ask = a.take_answer(3, Answer::Routine).unwrap();
        // approve() then records the answer like "Only this task"…
        assert_eq!(a.answer_site("https://mail.example", Answer::Routine), None);
        assert!(a.grants.task_sites.contains("https://mail.example"));
        assert_eq!(a.grants.level("https://mail.example"), None, "not saved for everyone");
        // …and the routine keeps it for its next runs, and only it.
        assert_eq!(ask.call.id, "call_7");
        assert_eq!(a.run_grants(&id).into_iter().collect::<Vec<_>>(), vec!["https://mail.example".to_string()]);
        let other = add(&mut a);
        assert!(a.run_grants(&other).is_empty());
        // A sensitive target asks every time, with the grant or without.
        let g = Grants { task_sites: a.run_grants(&id), ..Default::default() };
        let send = Target { label: "Send".into(), sensitive: Some("send".into()), password: false };
        assert!(matches!(policy::check_page("https://mail.example", "Click", &send, &g, false), policy::Decision::Ask(Approval::Sensitive { .. })));
        assert!(matches!(policy::check_page("https://mail.example", "Click", &Target::default(), &g, false), policy::Decision::Run));
        assert!(matches!(policy::check_consequential("Delete the space “Work”".into()), policy::Decision::Ask(_)));
        // The answer's word from the panel.
        assert_eq!(Answer::from_message(&json!({ "answer": "routine" })), Answer::Routine);
    }

    #[test]
    fn a_question_in_the_users_own_task_leaves_routines_alone() {
        let mut a = agent();
        let id = add(&mut a);
        a.t.phase = Phase::Acting;
        a.hold(site_ask(5), "q", 0);
        assert_eq!(a.t.phase, Phase::Asking);
        assert_eq!(a.routines.list.get(&id).unwrap().attention, None);
        assert!(a.take_answer(5, Answer::Routine).is_some());
        assert!(a.run_grants(&id).is_empty(), "only a routine's own question can grant it anything");
    }

    #[test]
    fn routine_runs_take_slots_and_are_busy() {
        let mut a = agent();
        let one = add(&mut a);
        let two = add(&mut a);
        assert_eq!((a.routine_runs(), a.routines_busy()), (0, Vec::<String>::new()));
        let t = run(&mut a, &one);
        // A user's own background task doesn't take a routine slot.
        let mine = a.add_task(Chat::new(chats::new_id(), Provider::Anthropic, "m".into()));
        a.task_mut(mine).unwrap().phase = Phase::Thinking;
        a.task_mut(mine).unwrap().background = true;
        assert_eq!(a.routine_runs(), 1);
        assert_eq!(a.routines_busy(), vec![one.clone()]);
        assert_eq!(a.routine_task(&one), Some(t));
        assert_eq!(a.routine_task(&two), None);
        // A page check makes its routine busy, without a slot.
        a.routines.checks.push(Check { id: two.clone(), tab: 9, req: 0, deadline: Instant::now() });
        let mut busy = a.routines_busy();
        busy.sort();
        assert_eq!(busy, vec![one.clone(), two.clone()]);
        assert_eq!(a.routine_runs(), 1);
        // Waiting for the user still holds its slot.
        a.t.phase = Phase::Asking;
        assert_eq!(a.routine_runs(), 1);
        a.t.phase = Phase::Idle;
        assert_eq!(a.routine_runs(), 0);
    }

    #[test]
    fn a_quiet_run_folds_into_one_line() {
        let mut a = agent();
        a.add_row(RowKind::Text, "Earlier: Anna asked about the invoice.", "");
        a.t.task_rows = a.t.chat.rows.len();
        a.add_row(RowKind::Note, "Mon 7 Dec 9:00", "");
        a.add_row(RowKind::Step { state: crate::agent::StepState::Done, undo: false }, "Read Inbox", "");
        a.add_row(RowKind::Step { state: crate::agent::StepState::Done, undo: false }, "Read Anna's thread", "");
        a.add_row(RowKind::Text, "Nothing new", "");
        a.fold_quiet("9:00");
        let rows: Vec<(RowKind, String, String)> = a.t.chat.rows.iter().map(|r| (r.kind.clone(), r.text.clone(), r.detail.clone())).collect();
        assert_eq!(rows.len(), 2, "earlier runs stay");
        assert_eq!(rows[1], (RowKind::Quiet, "9:00 — nothing new".into(), "2 steps".into()));
        assert_eq!(a.t.chat.rows[1].to_json()["kind"], "quiet");
        assert_eq!(Row::from_json(&a.t.chat.rows[1].to_json()).unwrap().kind, RowKind::Quiet, "it's saved as it is");
    }

    #[test]
    fn how_a_run_ended_and_who_is_told() {
        let quiet = run_outcome(End::Completed, Report::Changes, Some("Nothing new."), "");
        assert_eq!(quiet, Outcome::Quiet);
        assert!(!tells(&quiet), "nothing new: no notification");
        let found = run_outcome(End::Completed, Report::Changes, Some("Two emails need a reply:\n- Anna"), "");
        assert_eq!(found, Outcome::Reported("Two emails need a reply:".into()));
        assert!(tells(&found));
        // Every run reports, even "nothing new".
        assert_eq!(run_outcome(End::Completed, Report::Every, Some("Nothing new"), ""), Outcome::Reported("Nothing new".into()));
        assert_eq!(run_outcome(End::Failed, Report::Changes, None, "Your plan's limit was reached."), Outcome::Failed("Your plan's limit was reached.".into()));
        assert!(tells(&Outcome::Failed(String::new())));
        assert_eq!(run_outcome(End::Stopped, Report::Changes, Some("x"), ""), Outcome::Stopped);
        assert_eq!(run_outcome(End::Partial, Report::Changes, Some("Nothing new."), "Repeated steps."), Outcome::Partial("Repeated steps.".into()));
    }

    #[test]
    fn a_run_starts_a_fresh_conversation_in_the_same_chat() {
        let mut chat = Chat::new(42, Provider::Anthropic, "old".into());
        chat.history.push(crate::agent::types::Item::User("before".into()));
        chat.rows.push(Row { id: 1, kind: RowKind::Text, text: "Earlier report".into(), detail: String::new() });
        chat.open_calls.push("c1".into());
        chat.tools = Some(Vec::new());
        chat.notes_sent.insert("gmail".into());
        chat.trim_here = true;
        reset_for_run(&mut chat, "Replies needed", Provider::ChatGpt, "gpt-x");
        assert_eq!(chat.id, 42, "the same chat");
        assert_eq!(chat.rows.len(), 1, "earlier runs stay on screen");
        assert!(chat.history.is_empty() && chat.open_calls.is_empty() && chat.results.is_empty());
        assert!(chat.tools.is_none() && chat.notes_sent.is_empty() && !chat.trim_here, "tools are fixed again for the new conversation");
        assert_eq!((chat.provider, chat.model.as_str(), chat.title.as_str()), (Provider::ChatGpt, "gpt-x", "Replies needed"));
    }

    #[test]
    fn the_model_can_only_propose_and_the_users_click_creates() {
        let mut a = agent();
        let input = json!({ "name": "Replies needed", "prompt": "List unread email that needs a reply", "when": "weekdays", "at": "09:00", "report": "changes" });
        let told = a.propose(&input).unwrap();
        assert!(told.contains("Create"), "{told}");
        assert!(a.routines.list.list.is_empty(), "a proposal makes nothing");
        let row = a.t.chat.rows.last().unwrap().clone();
        assert_eq!(row.kind, RowKind::Proposal { routine: None, cancelled: false });
        assert_eq!(row.text, "Replies needed");
        let card: Value = serde_json::from_str(&row.detail).unwrap();
        assert_eq!(card["when"], "Every weekday at 9:00");
        // Bad input goes back to the model.
        assert!(a.propose(&json!({ "name": "x", "prompt": "y", "when": "every", "minutes": 1 })).unwrap_err().contains("15"));
        // Create: made once.
        let z = Fixed(0);
        let id = a.create_proposed(row.id, None, 1000, &z).unwrap();
        assert_eq!(a.routines.list.get(&id).unwrap().schedule, Schedule::Weekdays(Hm::parse("09:00").unwrap()));
        assert_eq!(a.t.chat.rows.last().unwrap().kind, RowKind::Proposal { routine: Some(id.clone()), cancelled: false });
        assert!(a.create_proposed(row.id, None, 1000, &z).is_err(), "not twice");
        assert_eq!(a.routines.list.list.len(), 1);
        // Change… then Save: the user's version.
        a.propose(&input).unwrap();
        let second = a.t.chat.rows.last().unwrap().id;
        let changed = Draft { name: "Mine".into(), ..draft(Schedule::Daily(Hm::parse("18:00").unwrap())) };
        let mine = a.create_proposed(second, Some(changed), 1000, &z).unwrap();
        assert_eq!(a.routines.list.get(&mine).unwrap().name, "Mine");
        // Cancel.
        a.propose(&input).unwrap();
        let third = a.t.chat.rows.last().unwrap().id;
        a.cancel_proposed(third);
        assert_eq!(a.t.chat.rows.last().unwrap().kind, RowKind::Proposal { routine: None, cancelled: true });
        assert!(a.create_proposed(third, None, 1000, &z).is_err());
        // A routine's own run can't propose routines.
        let rid = add(&mut a);
        run(&mut a, &rid);
        assert_eq!(a.propose(&input).unwrap_err(), NO_ROUTINES_HERE);
    }

    #[test]
    fn a_page_on_a_no_access_site_cant_be_watched() {
        let mut a = agent();
        a.grants.set_site("https://shop.example", Some(Level::Blocked));
        let page = |url: &str| draft(Schedule::Trigger(Trigger::Page { url: url.into(), watch: String::new(), minutes: 30 }));
        assert!(a.draft_allowed(&page("https://shop.example/item")).unwrap_err().contains("No access"));
        assert!(a.draft_allowed(&page("https://other.example/item")).is_ok());
        assert!(a.draft_allowed(&draft(Schedule::Every(60))).is_ok());
    }

    #[test]
    fn routine_chats_are_listed_under_routines_not_earlier() {
        let mut a = agent();
        let id = add(&mut a);
        a.routines.list.get_mut(&id).unwrap().chat = Some(77);
        a.saved = vec![
            chats::Entry { id: 77, title: "Replies needed".into(), provider: Provider::Anthropic, model: "m".into(), updated: 1, rows: 3 },
            chats::Entry { id: 78, title: "Lisbon".into(), provider: Provider::Anthropic, model: "m".into(), updated: 1, rows: 3 },
        ];
        let ids: Vec<u64> = a.chat_list().iter().filter_map(|c| c["id"].as_u64()).collect();
        assert_eq!(ids, vec![78]);
    }

    #[test]
    fn writing_in_a_routines_chat_between_runs_is_the_users_own_task() {
        let mut a = agent();
        let id = add(&mut a);
        run(&mut a, &id);
        a.attend();
        assert!(a.t.unattended, "not while its run goes");
        a.t.phase = Phase::Idle;
        a.attend();
        assert_eq!((a.t.origin.clone(), a.t.unattended, a.t.background), (Origin::User, false, false));
    }

    #[test]
    fn the_computers_own_zone_answers() {
        let now = now_secs() as i64;
        let o = LocalZone.offset(now);
        assert!(o.abs() <= 14 * 3600 && o % 900 == 0, "{o}");
        // Half a year away the offset differs by daylight saving at most.
        assert!((LocalZone.offset(now + 182 * 86_400) - o).abs() <= 3600);
        assert_eq!(routines::to_utc(routines::to_wall(now - now % 60, &LocalZone), &LocalZone) % 60, 0);
    }
}
