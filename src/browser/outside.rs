//! Other apps using the browser (spec 21), on the browser's side: the server on the local
//! channel (`crate::outside`), the approval card, and a task for each app.
//!
//! - An app that calls tools itself (MCP) gets a **session task**: a background, unattended
//!   task with `Origin::App { direct: true }`, named after the app. Each call joins its queue
//!   and runs through `next_call` → `start_call`, exactly like the agent's, with the same
//!   policy, questions, Undo and Stop. Its result goes back over the channel instead of into a
//!   conversation (`outside_reply`), and between calls the task waits for the app
//!   (`outside_turn_done`, in place of a model request). After `IDLE` without a call it ends
//!   quietly; the next call starts it again.
//! - `run_task` (and `browser --task`) starts an ordinary background task for the agent, on the
//!   user's provider, with `Origin::App { direct: false }`; its outcome goes back when it ends
//!   (`outside_run_ended`). An app's words are never taken as the user's own.
//! - An app acts only in tabs it opened, or one of the user's tabs the user shares with it
//!   ("Share this tab with Claude Code?"), never another task's.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{
    Browser, TIMER_AGENT, TabId,
    agent_run::{Ask, End, MAX_RUNNING_TASKS, Origin, Phase, Start, TaskId, Told},
    now_secs, post_from_worker,
    tools::{Outcome, TICK_MS},
};
use crate::{
    agent::{
        Chat, RowKind,
        budget::Budget,
        chats,
        policy::{self, Approval, Decision},
        types::{ToolCall, ToolOutput, ToolResult},
        worker::WorkerEvent,
    },
    outside::{
        broker::{self, Answer, Broker, ConnId, Hello},
        channel,
        clients::Clients,
        proto::Msg,
        server::{Event, Server},
        tools,
    },
    session,
};

/// An app's session task ends after this long without a call (its tabs stay a while).
const IDLE: Duration = Duration::from_secs(5 * 60);
/// The tools that act in a tab: one of the user's tabs must be shared first.
const PAGE_TOOLS: &[&str] = &["read_page", "find", "read_list", "act", "click", "type_text", "press_key", "scroll", "select_option", "screenshot", "wait_for"];
const CANCELLED: &str = "Cancelled by the app.";
const STOPPED_BY_USER: &str = "Stopped by the user.";
const NOT_RUN: &str = "Not run: the user stopped here.";
const OWN_PAGE: &str = "That's one of the browser's own pages.";

/// Budget exhaustion ends this direct-call session. Keep the limit through the same
/// inactivity window that normally rolls a direct session over to a fresh budget.
struct DirectLimit {
    until: Instant,
    output: String,
}

fn direct_limit_result(end: End, code: &str, steps: u32, reason: &str) -> String {
    json!({ "outcome": end.name(), "reason": code, "steps": steps, "error": reason, "retryAfterSeconds": IDLE.as_secs() }).to_string()
}

pub(super) struct OutsideUi {
    pub broker: Broker,
    server: Option<Server>,
    /// Each connection's session task.
    sessions: HashMap<ConnId, TaskId>,
    limits: HashMap<ConnId, DirectLimit>,
    /// Calls an app is waiting on, by their id in its task: (task, connection, the app's id).
    calls: HashMap<String, (TaskId, ConnId, String)>,
    /// Whole tasks apps handed over: the connection and call that wait for the outcome.
    runs: HashMap<TaskId, (ConnId, String)>,
    /// When each session task last heard from its app.
    heard: HashMap<TaskId, Instant>,
    /// The running browser's executable, for the setup snippets.
    exe: String,
}

impl OutsideUi {
    /// Load the list of apps and listen on this user's channel (if another browser already
    /// does, this one doesn't).
    pub fn start() -> OutsideUi {
        let clients = Clients::load(&session::user_data_dir().join("clients.json"));
        let broker = Broker::new(clients.on, clients);
        let server = channel::Listener::bind(&channel::default_name())
            .ok()
            .map(|l| Server::start(l, Arc::new(|e| post_from_worker(WorkerEvent::Outside(e)))));
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        OutsideUi { broker, server, sessions: HashMap::new(), limits: HashMap::new(), calls: HashMap::new(), runs: HashMap::new(), heard: HashMap::new(), exe }
    }

    fn send(&self, conn: ConnId, msg: Msg) {
        if let Some(s) = &self.server {
            s.send(conn, msg);
        }
    }

    fn close(&self, conn: ConnId, reason: &str) {
        if let Some(s) = &self.server {
            s.close(conn, reason);
        }
    }

    fn answer(&self, conn: ConnId, h: Hello) {
        match h {
            Hello::Welcome(id) => self.send(conn, Msg::Welcome { client_id: id }),
            Hello::Refused(why) => self.close(conn, &why),
            Hello::Ask => {}
        }
    }

    fn fail(&self, conn: ConnId, id: &str, why: &str) {
        self.send(conn, Msg::text(id, false, why));
    }
}

/// A tool's output as MCP content: text, or a screenshot and its line of text.
pub(super) fn content(output: &ToolOutput) -> Value {
    match output {
        ToolOutput::Text(t) => json!([{ "type": "text", "text": t }]),
        ToolOutput::Image { base64, media_type, note } => {
            json!([{ "type": "image", "data": base64, "mimeType": media_type }, { "type": "text", "text": note }])
        }
    }
}

/// What the user typed to the app's task in the panel, for the app with its next result.
pub(super) fn user_words(pending: &[String]) -> Option<String> {
    let words: Vec<&str> = pending.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && !s.starts_with("(The user undid")).collect();
    (!words.is_empty()).then(|| format!("The user wrote to you in the browser: {}", words.join("\n\n")))
}

/// How a whole task ended, for the app that handed it over (`browser --task --json`'s shape).
pub(super) fn run_outcome(task: TaskId, end: End, answer: &str, steps: u32, last: &str) -> (bool, Value) {
    let (outcome, error) = match end {
        End::Completed => ("done", None),
        End::Stopped => ("stopped", Some(if last.is_empty() { STOPPED_BY_USER } else { last })),
        End::Partial => ("partial", Some(if last.is_empty() { "The task partially completed." } else { last })),
        End::Failed => ("failed", Some(if last.is_empty() { "The task failed." } else { last })),
    };
    (end == End::Completed, json!({ "task": format!("t{task}"), "outcome": outcome, "answer": answer, "steps": steps, "error": error }))
}

/// A question in an app's task says which app it's for.
pub(super) fn label_for_app(ask: &mut Value, app: &str) {
    for k in ["title", "body"] {
        if let Some(s) = ask[k].as_str() {
            ask[k] = json!(s.replace("The agent", app).replace("the agent", app));
        }
    }
    ask["app"] = json!(app);
}

/// A tab an app's call names, as its session sees it.
pub(super) struct TabSeen {
    pub owner: Option<TaskId>,
    /// One of the session's tabs (it opened it, or the user shared it).
    pub mine: bool,
    /// Another task is working there, or it's the agent's sign-in tab.
    pub busy_elsewhere: bool,
    pub url: String,
}

/// What happens to an app's call before it runs.
#[derive(Debug, PartialEq)]
pub(super) enum Gate {
    /// On to the agent's own checks (`start_call`).
    Run,
    Refuse(String),
    /// It names one of the user's tabs: ask the user to share it.
    Share,
}

/// An app's call (`tool`, by task `me`, on `tab` if it names one): only the tools apps are
/// given; `navigate` and `close_tab` only in tabs it opened; one of the user's own tabs only
/// once they share it, and never one on a No access site or a browser page.
pub(super) fn gate(app: &str, me: TaskId, tool: &str, tab: Option<&TabSeen>, grants: &policy::Grants) -> Gate {
    if !tools::exposed(tool) {
        return Gate::Refuse(format!("There's no tool called {tool} here."));
    }
    let Some(tab) = tab else { return Gate::Run };
    if matches!(tool, "navigate" | "close_tab") {
        return if tab.owner == Some(me) { Gate::Run } else { Gate::Refuse(format!("{app} can only do that in a tab it opened (open_tab).")) };
    }
    if !PAGE_TOOLS.contains(&tool) || tab.owner.is_some() || tab.mine || tab.busy_elsewhere {
        return Gate::Run;
    }
    // One of the user's own tabs.
    if let Decision::Deny(m) = policy::check_read(&policy::origin_of(&tab.url), grants) {
        return Gate::Refuse(m);
    }
    if tab.url.is_empty() || tab.url == super::NEW_TAB_URL || tab.url.starts_with(super::UI_ORIGIN) {
        return Gate::Refuse(OWN_PAGE.into());
    }
    Gate::Share
}

/// Whether an app's session (task `me`) sees a tab opened by `owner` (None: the user's own).
pub(super) fn app_sees(me: TaskId, owner: Option<TaskId>) -> bool {
    owner.is_none_or(|o| o == me)
}

impl Browser {
    // ------------------------------------------------------------ the channel's events

    pub(super) fn on_outside(&mut self, ev: Event) {
        match ev {
            Event::Hello { conn, name, version, exe } => {
                let h = self.outside.broker.hello(conn, &name, &version, &exe, now_secs());
                if h == Hello::Ask {
                    // The card is in the panel: it opens, and the user is told if they're away.
                    self.set_agent_open(true);
                    if !self.host.window_active()
                        && !self.host.notify(&format!("{name} wants to use your browser"), "Allow it, or not, in the agent panel.", 0)
                    {
                        // A taskbar flash can't show the approval when the relay started us hidden.
                        self.host.bring_to_front();
                    }
                }
                self.outside.answer(conn, h);
            }
            Event::Call { conn, id, tool, input } => self.outside_call(conn, id, tool, input),
            Event::Cancel { conn, id } => self.outside_cancel(conn, &id),
            Event::Closed { conn } => self.outside_closed(conn),
        }
        self.agent_changed();
    }

    fn outside_call(&mut self, conn: ConnId, id: String, tool: String, input: Value) {
        if let Err(why) = self.outside.broker.check_call(conn, &tool, Instant::now()) {
            return self.outside.fail(conn, &id, &why);
        }
        if tool == tools::RUN_TASK {
            return self.outside_run_task(conn, id, &input);
        }
        if let Some(limit) = self.outside.limits.get(&conn) {
            if Instant::now() < limit.until {
                return self.outside.fail(conn, &id, &limit.output);
            }
            self.outside.limits.remove(&conn);
        }
        let Some(task) = self.outside_session(conn) else { return self.outside.fail(conn, &id, broker::NOT_READY) };
        let key = format!("o{conn}.{id}");
        self.outside.calls.insert(key.clone(), (task, conn, id));
        self.outside.heard.insert(task, Instant::now());
        self.with_task(task, |b| {
            b.agent.t.queue.push_back(ToolCall { id: key, name: tool, input: Ok(input) });
            if !b.agent.busy() {
                b.outside_wake();
            }
            let t = &mut b.agent.t;
            if t.phase == Phase::Thinking {
                // It was waiting for the app.
                t.phase = Phase::Acting;
                t.live_tool.clear();
            }
            if t.phase == Phase::Acting && t.op.is_none() && t.ask.is_none() && t.mcp_call.is_none() {
                b.next_call();
            }
            b.agent_changed();
        });
        self.host.set_timer(TIMER_AGENT, TICK_MS);
    }

    /// The app's session task, made the first time it calls.
    fn outside_session(&mut self, conn: ConnId) -> Option<TaskId> {
        if let Some(&id) = self.outside.sessions.get(&conn) {
            if self.agent.task(id).is_some() {
                return Some(id);
            }
        }
        let app = self.outside.broker.conn(conn)?.name.clone();
        let provider = self.agent.settings.provider.unwrap_or(self.agent.t.chat.provider);
        let model = self.agent.settings.model_for(provider);
        let id = self.agent.add_task(Chat::new(chats::new_id(), provider, model));
        let space = self.space;
        let t = self.agent.task_mut(id)?;
        t.background = true;
        t.unattended = true;
        t.origin = Origin::App { name: app.clone(), conn, direct: true };
        t.space = space;
        t.chat.title = app.clone();
        self.with_task(id, |b| {
            b.agent.add_row(
                RowKind::Notice,
                format!("What {app} reads here (pages, your tabs, history it searches) is sent to {app} (and whatever service it uses)."),
                "",
            );
            b.agent.add_row(RowKind::Note, format!("{app} is using the browser. Its tabs are in the Agent group; Stop ends what it's doing."), "");
        });
        self.outside.sessions.insert(conn, id);
        Some(id)
    }

    /// A session task starts working again (a call came while it was idle).
    fn outside_wake(&mut self) {
        let waiting = self.agent.running() >= MAX_RUNNING_TASKS;
        let run = self.agent.new_run();
        let t = &mut self.agent.t;
        t.run = run;
        t.cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        t.started = Some(Instant::now());
        t.ended = None;
        t.end = End::Completed;
        t.end_reason.clear();
        t.outcome.clear();
        t.unknown_effects = 0;
        t.chat.unknown_effects = 0;
        t.chat.terminal = None;
        t.task_rows = t.chat.rows.len();
        t.told = None;
        t.last_run = None;
        t.budget = Budget::default();
        t.calls.clear();
        t.chat.running = true;
        // A slot frees when another task ends (`flush_agent`).
        t.phase = if waiting { Phase::Waiting } else { Phase::Acting };
        let mine: Vec<TabId> = t.tabs.iter().copied().collect();
        for id in mine {
            if let Some(tab) = self.tab_mut(id) {
                tab.agent_until = None;
            }
        }
    }

    /// `run_task`: a whole task for the agent, in the background, on the user's provider.
    fn outside_run_task(&mut self, conn: ConnId, id: String, input: &Value) {
        let prompt = input["prompt"].as_str().unwrap_or_default().trim().to_string();
        if prompt.is_empty() {
            return self.outside.fail(conn, &id, "run_task needs a prompt.");
        }
        self.agent.ensure_creds();
        if self.agent.needs_setup() {
            let (_, v) = run_outcome(0, End::Failed, "", 0, "The browser's agent isn't set up. The user can set it up in the browser's agent panel.");
            return self.outside.fail(conn, &id, &v.to_string());
        }
        let app = self.outside.broker.conn(conn).map(|c| c.name.clone()).unwrap_or_default();
        let start = Start {
            text: prompt,
            sent: None,
            tab: None,
            context: Vec::new(),
            history: false,
            background: true,
            origin: Origin::App { name: app.clone(), conn, direct: false },
            parent: None,
            unattended: true,
            // In the user's own sessions (16), like the agent's own tasks.
            separate: false,
            research: false,
        };
        match self.start_task(start) {
            Some(task) => {
                self.outside.runs.insert(task, (conn, id));
                self.with_task(task, |b| {
                    b.agent.add_row(RowKind::Note, format!("{app} asked for this."), "");
                });
            }
            None => {
                let (_, v) = run_outcome(0, End::Failed, "", 0, "The task didn't start.");
                self.outside.fail(conn, &id, &v.to_string());
            }
        }
    }

    fn outside_cancel(&mut self, conn: ConnId, id: &str) {
        // A whole task: say where it stands. One waiting for the user stays for them to answer.
        if let Some((&task, _)) = self.outside.runs.iter().find(|(_, (c, i))| *c == conn && i == id) {
            let Some(t) = self.agent.task(task) else {
                self.outside.runs.remove(&task);
                return;
            };
            let steps = t.budget.used;
            if t.needs_user() {
                self.outside.runs.remove(&task);
                let v = json!({ "task": format!("t{task}"), "outcome": "needs_attention", "answer": "", "steps": steps, "error": "It's waiting for the user in the browser." });
                return self.outside.fail(conn, id, &v.to_string());
            }
            return self.stop_task(task, CANCELLED);
        }
        let key = format!("o{conn}.{id}");
        let Some(&(task, ..)) = self.outside.calls.get(&key) else { return };
        self.with_task(task, |b| {
            let t = &mut b.agent.t;
            if let Some(i) = t.queue.iter().position(|c| c.id == key) {
                t.queue.remove(i);
                let was_asking = t.ask.as_ref().is_some_and(|ask| ask.call.id == key);
                if was_asking {
                    t.ask = None;
                    t.phase = Phase::Acting;
                }
                b.outside_reply(ToolResult::error(&key, CANCELLED.to_string()));
                if was_asking {
                    b.next_call();
                }
            } else if t.op.as_ref().is_some_and(|op| op.call.id == key) {
                let op = t.op.take().expect("checked");
                let tab = op.tab;
                b.release_pointer(&op);
                b.finish_call(&key, op.row, op.interrupted(CANCELLED));
                b.hide_agent_overlay(tab);
                b.agent.t.phase = Phase::Acting;
                b.next_call();
            } else if t.ask.as_ref().is_some_and(|a| a.call.id == key) {
                let ask = t.ask.take().expect("checked");
                b.finish_call(&key, ask.row, Outcome::Declined(CANCELLED.into()));
                b.agent.t.phase = Phase::Acting;
                b.next_call();
            }
            b.agent_changed();
        });
    }

    fn outside_closed(&mut self, conn: ConnId) {
        self.outside.broker.closed(conn);
        self.outside.limits.remove(&conn);
        // A whole task carries on in the browser; nobody waits for its outcome now.
        self.outside.runs.retain(|_, (c, _)| *c != conn);
        self.outside.calls.retain(|_, (_, c, _)| *c != conn);
        if let Some(task) = self.outside.sessions.remove(&conn) {
            self.outside.heard.remove(&task);
            self.with_task(task, |b| {
                if b.agent.busy() {
                    let app = b.agent.t.origin.app().unwrap_or("The app").to_string();
                    // Nobody to tell: it left.
                    b.agent.t.told = Some(Told::Done);
                    b.stop_agent(&format!("{app} disconnected."));
                }
            });
        }
    }

    /// End these connections (the user removed the app, or turned this off): what they wait
    /// on ends with `reason`, their tasks stop, and they're told why.
    fn outside_end(&mut self, conns: Vec<ConnId>, reason: &str) {
        for conn in conns {
            let runs: Vec<TaskId> = self.outside.runs.iter().filter(|(_, (c, _))| *c == conn).map(|(t, _)| *t).collect();
            for task in runs {
                self.stop_task(task, reason);
            }
            if let Some(task) = self.outside.sessions.remove(&conn) {
                self.outside.heard.remove(&task);
                self.stop_task(task, reason);
            }
            self.outside.limits.remove(&conn);
            self.outside.close(conn, reason);
        }
    }

    // ------------------------------------------------------------ hooks in the agent's loop

    /// A call of an app's session task has its result: it goes back to the app, with anything
    /// the user typed to it meanwhile.
    pub(super) fn outside_reply(&mut self, result: ToolResult) {
        self.outside_reply_with_effect(result, false);
    }

    pub(super) fn outside_reply_with_effect(&mut self, result: ToolResult, unknown: bool) {
        let Some((_, conn, id)) = self.outside.calls.remove(&result.call_id) else { return };
        let mut output = content(&result.output);
        if unknown {
            output[0]["_meta"] = json!({ "effect": "unknown" });
        }
        if let Some(words) = user_words(&self.agent.t.pending) {
            self.agent.t.pending.clear();
            if let Some(list) = output.as_array_mut() {
                list.push(json!({ "type": "text", "text": words }));
            }
        }
        self.outside.send(conn, Msg::Result { id, ok: !result.is_error, output });
    }

    /// In place of a model request, for an app's session task: run what the app sent since,
    /// or wait for it.
    pub(super) fn outside_turn_done(&mut self) {
        if !self.agent.t.queue.is_empty() && self.agent.t.phase != Phase::Idle {
            self.agent.t.phase = Phase::Acting;
            return self.next_call();
        }
        // Calls that won't run now (Stop here at a check-in, Send now) are answered.
        let me = self.agent.t.id;
        let dropped: Vec<String> = self.outside.calls.iter().filter(|(_, (t, ..))| *t == me).map(|(k, _)| k.clone()).collect();
        for key in dropped {
            self.outside_reply(ToolResult::error(&key, NOT_RUN.to_string()));
        }
        let app = self.agent.t.origin.app().unwrap_or("the app").to_string();
        let t = &mut self.agent.t;
        t.phase = Phase::Thinking;
        t.live_tool = format!("Waiting for {app}");
        self.agent_changed();
    }

    pub(super) fn outside_budget_end(&mut self, end: End, code: &'static str, reason: &str) {
        let Some((conn, _)) = self.agent.t.origin.direct_app() else { return };
        let output = direct_limit_result(end, code, self.agent.t.budget.used, reason);
        let me = self.agent.t.id;
        let keys: Vec<_> = self.outside.calls.iter().filter(|(_, (t, ..))| *t == me).map(|(key, _)| key.clone()).collect();
        for key in keys {
            self.outside_reply(ToolResult::error(&key, output.clone()));
        }
        self.outside.heard.remove(&me);
        self.outside.limits.insert(conn, DirectLimit { until: Instant::now() + IDLE, output });
        self.agent.add_row(RowKind::Notice, reason, "");
        self.finish_run(end, reason);
    }

    /// An app's task ended (`finish_run`): a whole task's outcome goes back; a session's calls
    /// still waiting end, and a stop by the user keeps the app away for a minute.
    pub(super) fn outside_run_ended(&mut self) {
        let t = &self.agent.t;
        let me = t.id;
        if let Some((conn, id)) = self.outside.runs.remove(&me) {
            let steps = t.last_run.map_or(0, |(s, _)| s);
            let (ok, mut v) = run_outcome(me, t.end, t.answer().unwrap_or_default(), steps, &t.end_reason);
            if t.unknown_effects > 0 {
                v["unknownEffects"] = json!(t.unknown_effects);
            }
            self.outside.send(conn, Msg::text(&id, ok, &v.to_string()));
        }
        if let Some((conn, _)) = t.origin.direct_app() {
            let stopped = t.end == End::Stopped;
            let why = if t.end_reason.is_empty() { "Not run: its task in the browser ended.".to_string() } else { t.end_reason.clone() };
            let left: Vec<String> = self.outside.calls.iter().filter(|(_, (task, ..))| *task == me).map(|(k, _)| k.clone()).collect();
            for key in left {
                self.outside_reply(ToolResult::error(&key, why.to_string()));
            }
            if stopped {
                self.outside.broker.user_stopped(conn, Instant::now());
            }
        }
    }

    /// Before a call of an app's session task runs: only the tools it's given, `navigate` and
    /// `close_tab` only in its own tabs, and one of the user's tabs only once they share it.
    /// Some(going) if this handled the call.
    pub(super) fn outside_check(&mut self, call: &ToolCall, row: u64, input: &Value) -> Option<bool> {
        let (_, app) = self.agent.t.origin.direct_app()?;
        let app = app.to_string();
        let me = self.agent.t.id;
        let asked = input["tab_id"].as_u64().map(|v| v as TabId);
        // `navigate` and `close_tab` without a tab act on the task's own.
        let id = if matches!(call.name.as_str(), "navigate" | "close_tab") { asked.or(self.agent.t.tab) } else { asked };
        let seen = id.and_then(|id| self.tab(id)).map(|t| TabSeen {
            owner: t.owner,
            mine: self.agent.t.tabs.contains(&t.id),
            busy_elsewhere: self.agent.holder(t.id).is_some_and(|h| h != me) || self.agent.is_signin_tab(t.id),
            url: t.url.clone(),
        });
        match gate(&app, me, &call.name, seen.as_ref(), &self.agent.grants) {
            Gate::Run => None,
            Gate::Refuse(m) => {
                self.finish_call(&call.id, row, Outcome::Failed(m));
                Some(false)
            }
            Gate::Share => {
                let id = id.expect("a tab to share");
                let (url, title) = self.tab(id).map(|t| (t.url.clone(), t.title.clone())).unwrap_or_default();
                let approval = Approval::ShareTab { app, tab: id, title: policy::short(&title, 80), origin: policy::origin_of(&url) };
                Some(self.agent_ask(call.clone(), row, approval, Some(id)))
            }
        }
    }

    /// The user answered "Share this tab with …?". Returns true while the call is still going.
    pub(super) fn outside_share(&mut self, ask: Ask, yes: bool) -> bool {
        let Approval::ShareTab { tab, app, .. } = &ask.approval else { return false };
        if !yes {
            let msg = format!("The user didn't share that tab with {app}. Work in your own tab (open_tab) instead.");
            self.finish_call(&ask.call.id, ask.row, Outcome::Declined(msg));
            return false;
        }
        // The tab joins its tabs (held while it works; never closed with them).
        self.agent.t.tabs.insert(*tab);
        self.start_call(ask.call, ask.row)
    }

    /// The agent's timer: sessions whose app has gone quiet end.
    pub(super) fn outside_tick(&mut self) {
        let now = Instant::now();
        let quiet: Vec<TaskId> = self
            .outside
            .heard
            .iter()
            .filter(|(id, at)| now.duration_since(**at) >= IDLE && self.agent.task(**id).is_some_and(|t| t.phase == Phase::Thinking))
            .map(|(id, _)| *id)
            .collect();
        for id in quiet {
            self.outside.heard.remove(&id);
            self.with_task(id, |b| {
                b.agent.t.told = Some(Told::Done);
                b.finish_run(End::Completed, "Session ended after inactivity.");
            });
        }
    }

    /// Whether `get_browser_state` shows this tab to the current task: an app's session never
    /// sees another task's tabs.
    pub(super) fn outside_sees(&self, id: TabId) -> bool {
        if self.agent.t.origin.direct_app().is_none() {
            return true;
        }
        let me = self.agent.t.id;
        self.tab(id).is_some_and(|t| app_sees(me, t.owner))
    }

    // ------------------------------------------------------------ the panel

    /// "Let other apps use the browser": the switch, the cards, the apps, the setup.
    pub(super) fn outside_json(&self) -> Value {
        let mut v = self.outside.broker.to_json(&self.outside.exe);
        v["listening"] = json!(self.outside.server.is_some());
        v
    }

    pub(super) fn outside_message(&mut self, msg: &Value) {
        match msg["cmd"].as_str().unwrap_or_default() {
            "outsideOn" => {
                let ended = self.outside.broker.set_on(msg["on"] == true);
                self.outside_end(ended, broker::OFF);
            }
            "outsideRemove" => {
                let id = msg["id"].as_str().unwrap_or_default().to_string();
                let ended = self.outside.broker.remove_client(&id);
                self.outside_end(ended, broker::REMOVED);
            }
            "outsideAnswer" => {
                let (Some(conn), Some(answer)) = (msg["id"].as_u64(), msg["answer"].as_str().and_then(Answer::from_name)) else { return };
                if let Some(h) = self.outside.broker.answer(conn, answer, now_secs()) {
                    self.outside.answer(conn, h);
                }
            }
            _ => {}
        }
        self.agent_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_go_back_as_mcp_content() {
        assert_eq!(content(&ToolOutput::Text("<page_block>hi</page_block>".into())), json!([{ "type": "text", "text": "<page_block>hi</page_block>" }]));
        let shot = ToolOutput::Image { base64: "AAAA".into(), media_type: "image/jpeg", note: "Tab 3, 1280×800.".into() };
        assert_eq!(content(&shot), json!([{ "type": "image", "data": "AAAA", "mimeType": "image/jpeg" }, { "type": "text", "text": "Tab 3, 1280×800." }]));
    }

    #[test]
    fn what_the_user_types_to_an_apps_task_goes_with_its_next_result() {
        assert_eq!(user_words(&[]), None);
        assert_eq!(user_words(&["  ".into(), "(The user undid this step: Opened github.com.)".into()]), None, "an undo note isn't the user's words");
        assert_eq!(user_words(&["Use the staging site".into()]).as_deref(), Some("The user wrote to you in the browser: Use the staging site"));
    }

    #[test]
    fn a_whole_tasks_outcome_in_the_command_lines_shape() {
        let (ok, v) = run_outcome(7, End::Completed, "Total: $129.00", 12, "");
        assert!(ok);
        assert_eq!(v, json!({ "task": "t7", "outcome": "done", "answer": "Total: $129.00", "steps": 12, "error": null }));
        let (ok, v) = run_outcome(7, End::Stopped, "", 3, "");
        assert!(!ok);
        assert_eq!((v["outcome"].as_str(), v["error"].as_str()), (Some("stopped"), Some(STOPPED_BY_USER)));
        let (ok, v) = run_outcome(7, End::Partial, "First item checked.", 100, "Step limit.");
        assert!(!ok);
        assert_eq!(v["outcome"], "partial");
        assert_eq!(v["answer"], "First item checked.");
        let (_, v) = run_outcome(7, End::Failed, "", 0, "The agent isn't set up.");
        assert_eq!((v["outcome"].as_str(), v["error"].as_str()), (Some("failed"), Some("The agent isn't set up.")));
    }

    #[test]
    fn a_direct_budget_stop_returns_a_tool_error_payload_without_a_model_answer() {
        let payload = |end, code| serde_json::from_str::<Value>(&direct_limit_result(end, code, 100, "Session ended.")).unwrap();
        let partial = payload(End::Partial, "check_in");
        assert_eq!(partial, json!({ "outcome": "partial", "reason": "check_in", "steps": 100, "error": "Session ended.", "retryAfterSeconds": 300 }));
        let stopped = payload(End::Stopped, "check_in_declined");
        assert_eq!(stopped["outcome"], "stopped");
        assert_eq!(stopped["reason"], "check_in_declined");
        assert!(stopped.get("answer").is_none());
    }

    fn seen(owner: Option<TaskId>, mine: bool, url: &str) -> TabSeen {
        TabSeen { owner, mine, busy_elsewhere: false, url: url.into() }
    }

    #[test]
    fn an_app_gets_only_its_tools() {
        let g = policy::Grants::default();
        assert_eq!(gate("Claude Code", 5, "read_page", None, &g), Gate::Run);
        for tool in ["ask_user_to", "upload_file", "remember", "activate_tab", "gmail_send"] {
            assert_eq!(gate("Claude Code", 5, tool, None, &g), Gate::Refuse(format!("There's no tool called {tool} here.")), "{tool}");
        }
    }

    #[test]
    fn an_app_navigates_and_closes_only_tabs_it_opened() {
        let g = policy::Grants::default();
        let own = seen(Some(5), true, "https://github.com/");
        let users = seen(None, false, "https://mail.example/");
        let shared = seen(None, true, "https://mail.example/");
        for tool in ["navigate", "close_tab"] {
            assert_eq!(gate("Claude Code", 5, tool, Some(&own), &g), Gate::Run);
            let no = Gate::Refuse("Claude Code can only do that in a tab it opened (open_tab).".into());
            assert_eq!(gate("Claude Code", 5, tool, Some(&users), &g), no);
            assert_eq!(gate("Claude Code", 5, tool, Some(&shared), &g), no, "sharing a tab lets it read and act there, not take it away");
        }
    }

    #[test]
    fn the_users_tab_is_shared_only_when_they_say_so() {
        let mut g = policy::Grants::default();
        let users = seen(None, false, "https://mail.example/inbox");
        assert_eq!(gate("Claude Code", 5, "read_page", Some(&users), &g), Gate::Share);
        assert_eq!(gate("Claude Code", 5, "click", Some(&users), &g), Gate::Share);
        // Once shared, or its own: on to the agent's checks.
        assert_eq!(gate("Claude Code", 5, "read_page", Some(&seen(None, true, "https://mail.example/inbox")), &g), Gate::Run);
        assert_eq!(gate("Claude Code", 5, "read_page", Some(&seen(Some(5), true, "https://mail.example/")), &g), Gate::Run);
        // Another task's tab: not offered (the agent's checks turn it away).
        let other = TabSeen { busy_elsewhere: true, ..seen(None, false, "https://bank.example/") };
        assert_eq!(gate("Claude Code", 5, "read_page", Some(&other), &g), Gate::Run);
        assert_eq!(gate("Claude Code", 5, "read_page", Some(&seen(Some(9), false, "https://x.example/")), &g), Gate::Run);
        // No access is never asked about; nor are the browser's own pages.
        g.set_rule("mail.example", Some(policy::Level::Blocked));
        assert!(matches!(gate("Claude Code", 5, "read_page", Some(&users), &g), Gate::Refuse(_)));
        for url in ["", crate::platform::NEW_TAB_URL, &format!("{}settings.html", crate::platform::UI_ORIGIN)] {
            assert_eq!(gate("Claude Code", 5, "read_page", Some(&seen(None, false, url)), &g), Gate::Refuse(OWN_PAGE.into()), "{url}");
        }
    }

    #[test]
    fn an_app_never_sees_other_tasks_tabs() {
        assert!(app_sees(5, None), "the user's tabs are listed (reading one needs sharing)");
        assert!(app_sees(5, Some(5)), "its own");
        assert!(!app_sees(5, Some(6)), "another task's, or another app's");
    }

    #[test]
    fn an_apps_questions_name_the_app() {
        let mut ask = json!({ "title": "Let the agent click and type on github.com?", "body": "The agent wrote this address itself.", "buttons": [] });
        label_for_app(&mut ask, "Claude Code");
        assert_eq!(ask["title"], "Let Claude Code click and type on github.com?");
        assert_eq!(ask["body"], "Claude Code wrote this address itself.");
        assert_eq!(ask["app"], "Claude Code");
    }
}
