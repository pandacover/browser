//! The agent in the browser: the conversation loop, the questions it asks the user, setup
//! (a key, or Sign in with ChatGPT), and its two pages: the panel beside the page in the last
//! card, and the dock, a small card over the page while it works with the panel closed.
//!
//! The loop: the user's message goes out on a worker thread (`agent::worker`); the turn comes
//! back as `WorkerEvent::Turn`; its tool calls run one at a time (`tools.rs`), some waiting on
//! the page or on the user; once every call has its result the conversation goes out again.
//! Each request has a run number, so anything from a run that was stopped is ignored.

mod connections;

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{
    AGENT_BUSY, AGENT_PANEL_DIP, Browser, Rect, Surface, TIMER_AGENT, TabId, log, post_from_worker,
    tools::{self, Op, Outcome, Stage, TICK_MS, Undo},
};
use crate::{
    actions,
    agent::{
        self, Chat, EFFORTS, Row, RowKind, Settings, StepState, anthropic, creds, mcp,
        oauth::{self, Tokens},
        openai,
        policy::{self, Approval, Grants},
        types::{Item, Live, Provider, ProviderError, Stop, ToolCall, ToolResult, Turn},
        worker::{self, Auth, Job, WorkerEvent},
    },
    platform::{NEW_TAB_URL, View},
    session,
};

/// What the model is told when the user says no.
const NO: &str = "The user said no. Don't try another way around it; ask them what they'd like instead.";
/// Tool calls per message before the agent stops and checks in.
const MAX_STEPS: u32 = 60;
const MAX_PAST_CHATS: usize = 20;
/// How long the dock stays up with the outcome once a task ends (panel closed).
const DOCK_LINGER: Duration = Duration::from_secs(8);
/// The dock's size (CSS pixels) until its page says how big it is.
const DOCK_DEFAULT: (i32, i32) = (380, 52);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    Idle,
    /// A model request is streaming.
    Thinking,
    /// Running tool calls.
    Acting,
    /// Waiting for the user to answer a question.
    Asking,
}

/// An answer to a question. Site questions take all of them; the others are yes (`Once`,
/// `Task` or `Always`) or `No`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Answer {
    No,
    /// Run this call; save nothing.
    Once,
    /// Can act on this origin until the task ends.
    Task,
    /// Can act on this origin, saved.
    Always,
    /// No access to this site, saved; the call is declined.
    Never,
}

impl Answer {
    /// From the panel's `approve` message: `answer`, or the first form's `yes` (which was "Allow
    /// on this site", saved).
    pub fn from_message(msg: &Value) -> Answer {
        match msg["answer"].as_str() {
            Some("once") => Answer::Once,
            Some("task") => Answer::Task,
            Some("always") => Answer::Always,
            Some("never") => Answer::Never,
            Some(_) => Answer::No,
            None if msg["yes"] == true => Answer::Always,
            None => Answer::No,
        }
    }

    fn yes(self) -> bool {
        !matches!(self, Answer::No | Answer::Never)
    }
}

pub(super) struct SignIn {
    /// The tab the sign-in page opened in (None until its page is known).
    pub tab: Option<TabId>,
    cancel: Arc<AtomicBool>,
    purpose: SignInFor,
}

/// Whose sign-in it is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SignInFor {
    ChatGpt,
    /// A connected server (its id).
    Mcp(String),
}

/// A question to the user, and the call waiting on it.
pub(super) struct Ask {
    pub call: ToolCall,
    /// The step's row, which is also the question's id.
    pub row: u64,
    pub approval: Approval,
    /// The tab it's about, for a page action.
    pub tab: Option<TabId>,
}

pub(super) struct AgentUi {
    pub open: bool,
    /// The panel ([0]) and the dock ([1]) have loaded.
    pub ready: [bool; 2],
    pub views: [Option<View>; 2],
    pub bounds: [Rect; 2],
    /// The card pane the panel's webview is in.
    pub pane: usize,
    sent: [String; 2],
    dirty: bool,
    settings: Settings,
    pub grants: Grants,
    chat: Chat,
    past: Vec<Chat>,
    next_chat: u64,
    run: u64,
    cancel: Arc<AtomicBool>,
    pub phase: Phase,
    /// The tab it works in.
    pub tab: Option<TabId>,
    queue: VecDeque<ToolCall>,
    pub op: Option<Op>,
    ask: Option<Ask>,
    steps: u32,
    started: Option<Instant>,
    /// The history's length before this task's message (a refused task is taken back to it).
    checkpoint: usize,
    /// The last task's steps and seconds, for "5 steps · 24 s".
    last_run: Option<(u32, u64)>,
    /// Secrets, loaded on first use. Never sent to a webview.
    creds_loaded: bool,
    keys: HashMap<&'static str, String>,
    tokens: Option<Tokens>,
    chatgpt_models: Vec<(String, String)>,
    models_asked: bool,
    live_text: String,
    live_note: String,
    live_tool: String,
    pub undo: HashMap<u64, Undo>,
    done_text: HashMap<u64, String>,
    next_row: u64,
    next_req: u64,
    dock_size: (i32, i32),
    dock_until: Option<Instant>,
    dock_text: String,
    dock_shown: bool,
    pub signin: Option<SignIn>,
    setup_error: String,
    /// Why the site typed in Site permissions wasn't added.
    site_error: String,
    /// The user asked to change what runs the agent.
    setup_open: bool,
    /// Messages sent while it works (and notes like "the user undid…"), sent with the next request.
    pending: Vec<String>,
    /// Text asked before the agent was set up, put back in the composer afterwards.
    draft: Option<String>,
    draft_seq: u64,
    focus_seq: u64,
    /// The name `ui/agent-page.js` installs itself under, random per run of the browser.
    pub script_id: String,
    /// Something finished outside the event that started it (a tab loaded, a tab closed):
    /// carry on at the end of this batch of events.
    kick: bool,
    /// Connected servers: their status, tools and connections.
    mcp: mcp::manager::Manager,
    /// A connected tool's call under way (its call id and row).
    mcp_call: Option<(String, u64)>,
    /// A chat's first request is waiting (until then) for its servers' listings.
    tools_wait: Option<Instant>,
    /// What went wrong in Tools and connections.
    mcp_error: String,
    /// The servers changed since this chat's tools were fixed.
    mcp_changed: bool,
    /// Google's client and account as the view shows them (`google::Session::summary`).
    google: Value,
}

impl AgentUi {
    pub fn load() -> AgentUi {
        let settings = session::load_agent().map(|t| Settings::from_json(&t)).unwrap_or_default();
        let grants = Grants { rules: settings.rules.clone(), switches: settings.switches, ..Default::default() };
        let provider = settings.provider.unwrap_or(Provider::Anthropic);
        let model = settings.model_for(provider);
        AgentUi {
            open: false,
            ready: [false; 2],
            views: [None, None],
            bounds: [Rect::default(); 2],
            pane: 0,
            sent: [String::new(), String::new()],
            dirty: true,
            chat: Chat::new(1, provider, model),
            past: Vec::new(),
            next_chat: 2,
            run: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            phase: Phase::Idle,
            tab: None,
            queue: VecDeque::new(),
            op: None,
            ask: None,
            steps: 0,
            started: None,
            checkpoint: 0,
            last_run: None,
            creds_loaded: false,
            keys: HashMap::new(),
            tokens: None,
            chatgpt_models: Vec::new(),
            models_asked: false,
            live_text: String::new(),
            live_note: String::new(),
            live_tool: String::new(),
            undo: HashMap::new(),
            done_text: HashMap::new(),
            next_row: 0,
            next_req: 0,
            dock_size: DOCK_DEFAULT,
            dock_until: None,
            dock_text: String::new(),
            dock_shown: false,
            signin: None,
            setup_error: String::new(),
            site_error: String::new(),
            setup_open: false,
            pending: Vec::new(),
            draft: None,
            draft_seq: 0,
            focus_seq: 0,
            script_id: format!("_ag{}", oauth::random_token(12).replace('-', "_")),
            kick: false,
            mcp: Default::default(),
            mcp_call: None,
            tools_wait: None,
            mcp_error: String::new(),
            mcp_changed: false,
            google: Value::Null,
            settings,
            grants,
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn is_signin_tab(&self, id: TabId) -> bool {
        self.signin.as_ref().is_some_and(|s| s.tab == Some(id))
    }

    /// A sign-in page or its redirect back (never shown as a tile).
    pub fn signin_url(&self, url: &str) -> bool {
        url.starts_with(oauth::AUTHORIZE_URL) || url.starts_with("https://auth.openai.com/") || url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:1455")
    }

    pub fn next_request(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    pub fn set_row_text(&mut self, id: u64, text: String) {
        if let Some(r) = self.row_mut(id) {
            r.text = text;
            self.dirty = true;
        }
    }

    fn row_mut(&mut self, id: u64) -> Option<&mut Row> {
        self.chat.rows.iter_mut().rev().find(|r| r.id == id)
    }

    fn add_row(&mut self, kind: RowKind, text: impl Into<String>, detail: impl Into<String>) -> u64 {
        self.next_row += 1;
        let id = self.next_row;
        self.chat.rows.push(Row { id, kind, text: text.into(), detail: detail.into() });
        self.dirty = true;
        id
    }

    fn ensure_creds(&mut self) {
        if self.creds_loaded {
            return;
        }
        self.creds_loaded = true;
        for name in [creds::ANTHROPIC_KEY, creds::OPENAI_KEY] {
            if let Some(k) = creds::load(name) {
                self.keys.insert(name, k);
            }
        }
        self.tokens = creds::load(creds::CHATGPT).and_then(|t| Tokens::from_json(&t));
        self.google = agent::google::Session::google().summary();
        self.dirty = true;
    }

    fn configured(&self, p: Provider) -> bool {
        match p {
            Provider::Anthropic => self.keys.contains_key(creds::ANTHROPIC_KEY),
            Provider::OpenAi => self.keys.contains_key(creds::OPENAI_KEY),
            Provider::ChatGpt => self.tokens.is_some(),
        }
    }

    fn needs_setup(&self) -> bool {
        self.setup_open || self.settings.provider.is_none_or(|p| !self.configured(p))
    }

    fn save_settings(&mut self) {
        self.settings.rules = self.grants.rules.clone();
        self.settings.switches = self.grants.switches;
        session::save_agent(&self.settings.to_json());
    }

    fn models(&self, p: Provider) -> Vec<(String, String)> {
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(id, l)| (id.to_string(), l.to_string())).collect();
        match p {
            Provider::Anthropic => pairs(&anthropic::MODELS),
            Provider::OpenAi => pairs(&openai::KEY_MODELS),
            Provider::ChatGpt if !self.chatgpt_models.is_empty() => self.chatgpt_models.clone(),
            Provider::ChatGpt => pairs(&openai::KEY_MODELS),
        }
    }

    fn model_label(&self, p: Provider, id: &str) -> String {
        self.models(p).into_iter().find(|(m, _)| m == id).map_or_else(|| id.to_string(), |(_, l)| l)
    }

    /// The answer to a site question: what it changes. Returns the message to decline the call
    /// with, or None to run it; settings need saving if `rules` changed.
    fn answer_site(&mut self, origin: &str, answer: Answer) -> Option<String> {
        match answer {
            Answer::No => Some(NO.into()),
            Answer::Once => None,
            Answer::Task => {
                self.grants.task_sites.insert(origin.to_string());
                None
            }
            Answer::Always => {
                let site = policy::stored_site(origin).unwrap_or_else(|| origin.to_string());
                self.grants.set_rule(&site, Some(policy::Level::Act));
                None
            }
            Answer::Never => {
                self.grants.set_site(origin, Some(policy::Level::Blocked));
                Some(format!("The user blocked the agent on {}.", policy::site_name(origin)))
            }
        }
    }

    /// The browser is quitting: connected local servers stop.
    pub fn shutdown(&mut self) {
        self.mcp.shutdown();
    }

    /// A task (one message and everything it led to) ended: what was allowed for it ends too.
    fn end_task(&mut self) {
        self.grants.task_sites.clear();
    }

    /// Put the current conversation away and start a new one.
    fn new_chat(&mut self, provider: Provider, model: String) {
        let old = std::mem::replace(&mut self.chat, Chat::new(self.next_chat, provider, model));
        self.next_chat += 1;
        if !old.rows.is_empty() {
            self.past.insert(0, old);
            self.past.truncate(MAX_PAST_CHATS);
        }
        self.grants.seen.clear();
        self.grants.user_hosts.clear();
        self.grants.mcp_chat.clear();
        self.end_task();
        self.last_run = None;
        self.dirty = true;
    }

    /// The step running now, short, for the sidebar ("reading “Inbox”").
    fn current_step(&self) -> String {
        let running = self.chat.rows.iter().rev().find(|r| matches!(r.kind, RowKind::Step { state: StepState::Running, .. }));
        let text = match (running, self.phase) {
            (Some(r), _) => r.text.clone(),
            (None, Phase::Thinking) if !self.live_tool.is_empty() => self.live_tool.clone(),
            (None, Phase::Thinking) => "thinking".into(),
            _ => String::new(),
        };
        let mut chars = text.chars();
        match chars.next() {
            Some(c) => c.to_lowercase().chain(chars).collect(),
            None => text,
        }
    }
}

impl Browser {
    fn agent_changed(&mut self) {
        self.agent.dirty = true;
        self.ui_dirty = true;
    }

    // ------------------------------------------------------------ panel and dock

    pub(super) fn toggle_agent(&mut self) {
        self.set_agent_open(!self.agent.open);
    }

    fn set_agent_open(&mut self, open: bool) {
        self.agent.ensure_creds();
        if open && self.fullscreen {
            self.set_fullscreen(false);
        }
        if self.agent.open != open {
            self.agent.open = open;
            self.agent_changed();
            self.layout();
        }
        if open {
            self.agent.focus_seq += 1;
            self.agent.dirty = true;
            if let Some(v) = &self.agent.views[0] {
                v.focus();
            }
            self.ask_for_models();
        } else {
            self.focus_content();
        }
    }

    /// The panel beside the page in the last card (moved there when a split shows), parked just
    /// outside the card while closed so it keeps its picture; and the dock.
    pub(super) fn place_agent(&mut self) {
        if self.minimized {
            return;
        }
        let pane = self.last_pane();
        let r = self.pane_rects()[pane];
        if let Some(view) = self.agent.views[0].clone() {
            if self.agent.pane != pane && self.host.move_to_pane(&view, pane).is_ok() {
                self.agent.pane = pane;
                self.agent.bounds[0] = Rect::default();
            }
            let (pw, ph) = (r.width().max(0), r.height().max(0));
            let top = self.toolbar_height().min(ph);
            let w = self.agent_panel_width();
            let b = if w > 0 {
                Rect { left: pw - w, top, right: pw, bottom: ph }
            } else {
                let full = self.host.scale(AGENT_PANEL_DIP);
                Rect { left: pw + 1, top, right: pw + 1 + full, bottom: ph }
            };
            if b != self.agent.bounds[0] {
                view.set_bounds(b);
                self.agent.bounds[0] = b;
            }
        }
        self.place_dock();
    }

    fn dock_shown(&self) -> bool {
        !self.agent.open
            && !self.fullscreen
            && !self.command_shown
            && self.agent.ready[1]
            && (self.agent.busy() || self.agent.dock_until.is_some())
    }

    /// The dock: centered near the bottom of the card on screen.
    fn place_dock(&mut self) {
        let shown = self.agent.dock_shown && !self.minimized;
        let pane = self.active.map_or(0, |id| self.pane_index(id));
        let r = self.pane_rects()[pane];
        let s = |v: i32| self.host.scale(v);
        let w = s(self.agent.dock_size.0).min((r.width() - s(40)).max(s(160)));
        let h = s(self.agent.dock_size.1);
        let x = r.left + (r.width() - w) / 2;
        let y = r.bottom - s(20) - h;
        self.host.place_dock(Rect { left: x, top: y, right: x + w, bottom: y + h }, shown);
        let b = Rect { left: 0, top: 0, right: w, bottom: h };
        if let Some(v) = &self.agent.views[1] {
            if b != self.agent.bounds[1] {
                v.set_bounds(b);
                self.agent.bounds[1] = b;
            }
        }
    }

    /// Send the panel and the dock what they show, if it changed.
    pub(super) fn flush_agent(&mut self) {
        AGENT_BUSY.set(self.agent.busy());
        if std::mem::take(&mut self.agent.kick) {
            self.agent_continue();
        }
        if self.agent.dock_until.is_some_and(|t| Instant::now() >= t) {
            self.agent.dock_until = None;
            self.agent.dirty = true;
        }
        let shown = self.dock_shown();
        if shown != self.agent.dock_shown {
            self.agent.dock_shown = shown;
            self.place_dock();
        }
        AGENT_BUSY.set(self.agent.busy());
        if !self.agent.dirty && !self.ui_dirty {
            return;
        }
        self.agent.dirty = false;
        for i in 0..2 {
            if !self.agent.ready[i] {
                continue;
            }
            let Some(view) = self.agent.views[i].clone() else { continue };
            let state = self.agent_state(if i == 0 { "panel" } else { "dock" }).to_string();
            if state != self.agent.sent[i] {
                view.post_json(&state);
                self.agent.sent[i] = state;
            }
        }
    }

    /// The toolbar's Agent button: "open", "attn" (it needs you), "busy" or "off".
    pub(super) fn agent_button_state(&self) -> &'static str {
        match (self.agent.open, self.agent.phase) {
            (true, _) => "open",
            (false, Phase::Asking) => "attn",
            (false, Phase::Idle) => "off",
            (false, _) => "busy",
        }
    }

    /// The sidebar's mark on the tab the agent works in.
    pub(super) fn agent_tab_marker(&self, id: TabId) -> Value {
        if !self.agent.busy() || self.agent.tab != Some(id) {
            return Value::Null;
        }
        json!({
            "state": if self.agent.phase == Phase::Asking { "needs" } else { "run" },
            "step": self.agent.current_step(),
        })
    }

    /// The tab the agent is working in (kept awake and out of the archive).
    pub(super) fn agent_busy_tab(&self) -> Option<TabId> {
        self.agent.tab.filter(|_| self.agent.busy())
    }

    fn tab_json(&self, id: TabId) -> Value {
        match self.tab(id) {
            Some(t) => {
                let new_tab = t.url == NEW_TAB_URL || t.url.is_empty();
                json!({
                    "id": t.id,
                    "title": if new_tab { "New tab" } else if t.title.is_empty() { t.url.as_str() } else { t.title.as_str() },
                    "url": if new_tab { "" } else { t.url.as_str() },
                    "favicon": t.favicon,
                })
            }
            None => Value::Null,
        }
    }

    fn ask_json(&self, ask: &Ask) -> Value {
        let (title, body, yes, warn, url) = match &ask.approval {
            Approval::Site { origin } => {
                let site = policy::site_name(origin);
                return json!({
                    "id": ask.row,
                    "title": format!("Let the agent click and type on {site}?"),
                    "body": "Allow keeps it for this site; you can change it in Site permissions. It still asks before anything that buys, sends or deletes.",
                    "buttons": [
                        { "answer": "always", "label": "Allow" },
                        { "answer": "task", "label": "Only this task" },
                    ],
                    "no": "Not now",
                    "more": { "answer": "never", "label": format!("Never on {site}") },
                    "warn": false,
                    "url": "",
                    "tab": ask.tab.map(|t| self.tab_json(t)),
                });
            }
            Approval::Sensitive { origin, what } => (
                format!("{what}?"),
                format!("This could buy, send, delete or sign in on {}, so the agent always asks first.", policy::site_name(origin)),
                "Allow".to_string(),
                true,
                String::new(),
            ),
            Approval::Url { url } => (
                "Open this address?".to_string(),
                "The agent wrote this address itself. An address can carry information to a site, so check it first.".to_string(),
                "Open it".to_string(),
                false,
                url.clone(),
            ),
            Approval::Consequential { what } => (format!("{what}?"), "This can't be undone.".to_string(), "Go ahead".to_string(), true, String::new()),
            Approval::McpServer { name, what, every: false, .. } => {
                return json!({
                    "id": ask.row,
                    "title": format!("Let {name} make changes?"),
                    "body": what,
                    "buttons": [
                        { "answer": "task", "label": "Allow for this chat" },
                        { "answer": "once", "label": "Just this once" },
                    ],
                    "no": "No",
                    "more": null,
                    "warn": false,
                    "url": "",
                    "tab": null,
                });
            }
            Approval::McpServer { name, what, every: true, .. } => {
                (format!("Let {name} do this?"), what.clone(), "Allow".to_string(), false, String::new())
            }
            Approval::McpDestructive { name, what, .. } => {
                (format!("Let {name} do this?"), format!("{what}. {name} says this can't be undone."), "Allow".to_string(), true, String::new())
            }
        };
        json!({
            "id": ask.row,
            "title": title,
            "body": body,
            "buttons": [{ "answer": "once", "label": yes }],
            "no": "Not now",
            "more": null,
            "warn": warn,
            "url": url,
            "tab": ask.tab.map(|t| self.tab_json(t)),
        })
    }

    fn agent_state(&self, mode: &str) -> Value {
        let a = &self.agent;
        let provider = a.settings.provider;
        let model = provider.map(|p| a.settings.model_for(p)).unwrap_or_default();
        let setup = a.needs_setup().then(|| {
            json!({
                "waiting": a.signin.is_some(),
                "error": a.setup_error,
                "back": provider.is_some_and(|p| a.configured(p)),
                "hints": {
                    "anthropic": a.keys.get(creds::ANTHROPIC_KEY).map(|k| creds::hint(k)),
                    "openai": a.keys.get(creds::OPENAI_KEY).map(|k| creds::hint(k)),
                    "chatgpt": a.tokens.as_ref().map(|t| if t.email.is_empty() { "Signed in".to_string() } else { t.email.clone() }),
                },
            })
        });
        let rows: Vec<Value> = a.chat.rows.iter().map(Row::to_json).collect();
        json!({
            "type": "state",
            "mode": mode,
            "setup": setup,
            "provider": provider.map(|p| json!({
                "id": p.name(),
                "model": model,
                "modelLabel": a.model_label(p, &model),
                "account": if p == Provider::ChatGpt { "ChatGPT plan" } else { "your key" },
                "company": p.company(),
            })),
            "models": provider.map(|p| a.models(p).into_iter().map(|(id, label)| json!({ "id": id, "label": label })).collect::<Vec<_>>()).unwrap_or_default(),
            "effort": (provider == Some(Provider::Anthropic)).then(|| a.settings.effort.clone()),
            "efforts": EFFORTS,
            "chat": { "id": a.chat.id, "title": a.chat.title, "rows": rows },
            "live": { "text": a.live_text, "note": a.live_note, "tool": a.live_tool },
            "phase": match a.phase { Phase::Idle => "idle", Phase::Thinking => "thinking", Phase::Acting => "acting", Phase::Asking => "asking" },
            "step": a.current_step(),
            "ask": a.ask.as_ref().map(|k| self.ask_json(k)),
            "tab": a.tab.map(|t| self.tab_json(t)),
            "current": self.active.map(|t| self.tab_json(t)),
            "here": a.tab.is_some() && a.tab == self.active,
            "lastRun": a.last_run.map(|(steps, secs)| json!({ "steps": steps, "secs": secs })),
            "dockText": a.dock_text,
            "history": a.past.iter().map(|c| json!({ "id": c.id, "title": c.title })).collect::<Vec<_>>(),
            "draft": a.draft,
            "draftSeq": a.draft_seq,
            "focus": a.focus_seq,
            "keys": { "toggle": actions::shortcut("Ctrl+J") },
            "sites": a.grants.rules.iter().map(|r| json!({ "site": r.site, "level": r.level.name() })).collect::<Vec<_>>(),
            "switches": { "history": a.grants.switches.history, "navigate": a.grants.switches.navigate, "act": a.grants.switches.act },
            "siteError": a.site_error,
            "mcp": a.mcp_json(),
        })
    }

    // ------------------------------------------------------------ messages from its pages

    pub(super) fn on_agent_message(&mut self, surface: Surface, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            log(&format!("bad agent message: {raw}"));
            return;
        };
        let i = usize::from(surface == Surface::AgentDock);
        if i == 1 && msg["cmd"] != "ready" && msg["cmd"] != "size" {
            self.host.dock_used();
        }
        let text = |k: &str| msg[k].as_str().unwrap_or_default().to_string();
        match msg["cmd"].as_str().unwrap_or_default() {
            "ready" => {
                self.agent.ready[i] = true;
                self.agent.sent[i].clear();
                self.agent.dirty = true;
                if i == 0 {
                    self.agent.ensure_creds();
                }
            }
            "send" => {
                let tab = self.active;
                self.agent.draft = None;
                self.agent_start(&text("text"), tab);
            }
            "stop" => self.stop_agent("Stopped."),
            "approve" => {
                if let Some(id) = msg["id"].as_u64() {
                    self.approve(id, Answer::from_message(&msg));
                }
            }
            "undo" => {
                if let Some(id) = msg["id"].as_u64() {
                    self.undo_step(id);
                }
            }
            "setup" => self.setup_key(&text("provider"), &text("key")),
            "signIn" => self.start_sign_in(),
            "cancelSignIn" => self.cancel_sign_in(),
            "changeProvider" => {
                self.agent.setup_open = true;
                self.agent.setup_error.clear();
                self.agent.dirty = true;
            }
            "closeSetup" => {
                self.agent.setup_open = false;
                self.agent.dirty = true;
            }
            "useProvider" => {
                // Switch to one that's already set up.
                if let Some(p) = Provider::from_name(&text("provider")).filter(|&p| self.agent.configured(p)) {
                    self.agent.settings.provider = Some(p);
                    self.agent.setup_open = false;
                    self.agent.save_settings();
                    self.agent.dirty = true;
                    self.ask_for_models();
                }
            }
            "forget" => {
                if let Some(p) = Provider::from_name(&text("provider")) {
                    let name = match p {
                        Provider::Anthropic => creds::ANTHROPIC_KEY,
                        Provider::OpenAi => creds::OPENAI_KEY,
                        Provider::ChatGpt => creds::CHATGPT,
                    };
                    creds::delete(name);
                    self.agent.keys.remove(name);
                    if p == Provider::ChatGpt {
                        self.agent.tokens = None;
                    }
                    self.agent.dirty = true;
                }
            }
            "chooseModel" => {
                let model = text("model");
                if let Some(p) = self.agent.settings.provider.filter(|&p| self.agent.models(p).iter().any(|(m, _)| *m == model)) {
                    self.agent.settings.set_model(p, &model);
                    self.agent.save_settings();
                    self.agent.dirty = true;
                }
            }
            "effort" => {
                let effort = text("effort");
                if EFFORTS.contains(&effort.as_str()) {
                    self.agent.settings.effort = effort;
                    self.agent.save_settings();
                    self.agent.dirty = true;
                }
            }
            "newChat" if !self.agent.busy() => {
                let p = self.agent.settings.provider.unwrap_or(self.agent.chat.provider);
                let model = self.agent.settings.model_for(p);
                self.agent.new_chat(p, model);
                self.agent.focus_seq += 1;
            }
            "openChat" if !self.agent.busy() => {
                let id = msg["id"].as_u64().unwrap_or(0);
                if let Some(i) = self.agent.past.iter().position(|c| c.id == id) {
                    let chat = self.agent.past.remove(i);
                    let old = std::mem::replace(&mut self.agent.chat, chat);
                    if !old.rows.is_empty() {
                        self.agent.past.insert(0, old);
                    }
                    self.agent.grants.seen.clear();
                    self.agent.grants.user_hosts.clear();
                    self.agent.grants.mcp_chat.clear();
                    self.agent.last_run = None;
                    self.agent.dirty = true;
                }
            }
            "close" => self.set_agent_open(false),
            "open" => self.set_agent_open(true),
            "toggle" => self.toggle_agent(),
            "showMe" => {
                if let Some(tab) = self.agent.ask.as_ref().and_then(|a| a.tab).or(self.agent.tab).filter(|&t| self.tab(t).is_some()) {
                    self.activate(tab);
                    self.focus_content();
                }
            }
            "openLink" => {
                let url = text("url");
                if url.starts_with("https://") {
                    self.open_tab(url, true, self.active);
                }
            }
            "size" => {
                let w = msg["width"].as_f64().unwrap_or(DOCK_DEFAULT.0 as f64).ceil() as i32;
                let h = msg["height"].as_f64().unwrap_or(DOCK_DEFAULT.1 as f64).ceil() as i32;
                let size = (w.clamp(160, 720), h.clamp(40, 640));
                if size != self.agent.dock_size {
                    self.agent.dock_size = size;
                    self.place_dock();
                }
            }
            "focusPage" => self.focus_content(),
            "setSite" => {
                let level = msg["level"].as_str().and_then(policy::Level::from_name);
                let typed = text("site");
                let site = match self.agent.grants.rules.iter().find(|r| r.site == typed) {
                    Some(r) => Ok(r.site.clone()),
                    None => policy::normalize_site(&typed),
                };
                match site {
                    Ok(site) => {
                        self.agent.grants.set_rule(&site, level);
                        self.agent.site_error.clear();
                        self.agent.save_settings();
                        self.ui_dirty = true;
                    }
                    Err(e) => self.agent.site_error = e,
                }
                self.agent.dirty = true;
            }
            "setSwitch" => {
                let on = msg["on"].as_bool().unwrap_or(true);
                if self.agent.grants.switches.set(&text("name"), on) {
                    self.agent.save_settings();
                }
                self.agent.dirty = true;
            }
            "newChat" | "openChat" => {}
            other if self.on_mcp_message(other, &msg) => {}
            other => log(&format!("unknown agent command: {other}")),
        }
    }

    /// The tab menu's "Agent on this site": the level for the site the tab is on (None: ask).
    pub(super) fn set_tab_site(&mut self, id: TabId, level: Option<policy::Level>) {
        let Some(url) = self.tab(id).map(|t| t.url.clone()) else { return };
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.starts_with(super::UI_ORIGIN) {
            return;
        }
        if self.agent.grants.set_site(&policy::origin_of(&url), level).is_some() {
            self.agent.save_settings();
            self.agent_changed();
        }
    }

    /// The level the tab menu shows for a tab's site: "act", "read", "blocked", "ask", or null
    /// for a page that isn't a web site.
    pub(super) fn tab_site_level(&self, url: &str) -> Value {
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.starts_with(super::UI_ORIGIN) {
            return Value::Null;
        }
        json!(self.agent.grants.level(&policy::origin_of(url)).map_or("ask", policy::Level::name))
    }

    /// "Ask the agent" from a tab's menu: open the panel about that tab.
    pub(super) fn ask_about_tab(&mut self, id: TabId) {
        self.activate(id);
        self.set_agent_open(true);
    }

    /// The command bar's "Ask the agent: …".
    pub(super) fn ask_from_command_bar(&mut self, text: &str) {
        self.set_agent_open(true);
        let tab = self.active;
        self.agent_start(text, tab);
    }

    /// The new tab page asked something ("ask") or picked somewhere to go ("go"). Only the new
    /// tab page itself can send these (the platform checks the sender's address).
    pub(super) fn on_new_tab_message(&mut self, id: TabId, raw: &str) {
        // Each platform only passes on messages from the new tab page; check again here.
        if !self.tab(id).is_some_and(|t| t.url == NEW_TAB_URL || t.url.is_empty()) {
            return;
        }
        let msg: Value = match serde_json::from_str::<Value>(raw) {
            Ok(Value::String(s)) => serde_json::from_str(&s).unwrap_or(Value::Null),
            Ok(v) => v,
            Err(_) => return,
        };
        let text = msg["text"].as_str().unwrap_or_default().to_string();
        match msg["cmd"].as_str().unwrap_or_default() {
            "ask" => {
                self.set_agent_open(true);
                self.agent_start(&text, Some(id));
            }
            "go" => {
                if let Some(url) = tools::address_to_url(&text) {
                    if let Some(view) = self.tab(id).and_then(|t| t.view.clone()) {
                        let _ = view.navigate(&url);
                        view.focus();
                    }
                }
            }
            other => log(&format!("unknown new tab page command: {other}")),
        }
    }

    // ------------------------------------------------------------ setup

    fn setup_key(&mut self, provider: &str, key: &str) {
        let key = key.trim();
        let (p, name, prefix, company) = match provider {
            "anthropic" => (Provider::Anthropic, creds::ANTHROPIC_KEY, "sk-ant-", "Anthropic"),
            "openai" => (Provider::OpenAi, creds::OPENAI_KEY, "sk-", "OpenAI"),
            _ => return,
        };
        self.agent.dirty = true;
        if key.is_empty() {
            return;
        }
        if !key.starts_with(prefix) || key.chars().any(char::is_whitespace) {
            self.agent.setup_error = format!("That doesn't look like an {company} key. They start with {prefix}");
            return;
        }
        if let Err(e) = creds::save(name, key) {
            self.agent.setup_error = format!("Couldn't save the key: {e}");
            return;
        }
        self.agent.keys.insert(name, key.to_string());
        self.agent.settings.provider = Some(p);
        self.agent.setup_open = false;
        self.agent.setup_error.clear();
        self.agent.save_settings();
        self.agent.draft_seq += 1;
        self.agent.focus_seq += 1;
        self.ui_dirty = true;
    }

    fn start_sign_in(&mut self) {
        if let Some(tab) = self.agent.signin.as_ref().filter(|s| s.purpose == SignInFor::ChatGpt).and_then(|s| s.tab) {
            self.activate(tab);
            return;
        }
        self.cancel_sign_in();
        if self.agent.settings.host_id.is_empty() {
            self.agent.settings.host_id = oauth::new_host_id();
            self.agent.save_settings();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let client = self.agent.settings.chatgpt_client_id.clone();
        match worker::sign_in(client.as_deref(), &self.agent.settings.host_id, cancel.clone(), post_from_worker) {
            Ok(url) => {
                let tab = self.open_tab(url, true, self.active);
                self.agent.signin = Some(SignIn { tab: Some(tab), cancel, purpose: SignInFor::ChatGpt });
                self.agent.setup_error.clear();
            }
            Err(e) => self.agent.setup_error = format!("Couldn't start signing in: {e}"),
        }
        self.agent.dirty = true;
    }

    fn on_sign_in(&mut self, result: Result<Tokens, String>) {
        if self.agent.signin.as_ref().is_none_or(|s| s.purpose != SignInFor::ChatGpt) {
            return;
        }
        let Some(s) = self.agent.signin.take() else { return };
        if let Some(tab) = s.tab {
            self.discard_tab(tab);
        }
        match result {
            Ok(t) if !t.has_plan_scope() => {
                self.agent.setup_error = "This ChatGPT account can't run the agent on its plan. It needs a Plus or Pro plan.".into();
            }
            Ok(t) => match creds::save(creds::CHATGPT, &t.to_json()) {
                Ok(()) => {
                    if !t.client_id.is_empty() {
                        self.agent.settings.chatgpt_client_id = Some(t.client_id.clone());
                    }
                    self.agent.settings.provider = Some(Provider::ChatGpt);
                    self.agent.setup_open = false;
                    self.agent.setup_error.clear();
                    self.agent.save_settings();
                    self.agent.tokens = Some(t);
                    self.agent.models_asked = false;
                    self.agent.draft_seq += 1;
                    self.ask_for_models();
                }
                Err(e) => self.agent.setup_error = format!("Couldn't save the sign-in: {e}"),
            },
            Err(e) => self.agent.setup_error = e,
        }
        self.set_agent_open(true);
        self.agent_changed();
    }

    /// The ChatGPT plan's models, once per run.
    fn ask_for_models(&mut self) {
        if self.agent.settings.provider != Some(Provider::ChatGpt) || self.agent.models_asked {
            return;
        }
        if let Some(t) = self.agent.tokens.clone() {
            self.agent.models_asked = true;
            worker::list_models(t, post_from_worker);
        }
    }

    /// Close the sign-in tab without a trace: not in history (never recorded), the archive or
    /// the reopen list. Its addresses carry sign-in codes.
    fn discard_tab(&mut self, id: TabId) {
        let Some(url) = self.tab(id).map(|t| t.url.clone()) else { return };
        self.remove_tab(id, false);
        self.library.unarchive(&url);
    }

    // ------------------------------------------------------------ the conversation

    /// The user asked something (panel, new tab page, command bar). `tab`: the tab they asked
    /// from, where the agent starts.
    fn agent_start(&mut self, text: &str, tab: Option<TabId>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.agent.ensure_creds();
        if self.agent.needs_setup() {
            self.agent.draft = Some(text);
            self.agent.draft_seq += 1;
            self.set_agent_open(true);
            return;
        }
        self.agent.grants.user_hosts.extend(policy::hosts_in(&text));
        self.agent.dock_until = None;
        if self.agent.busy() {
            // Goes with the next request.
            self.agent.add_row(RowKind::User, &text, "");
            self.agent.pending.push(text);
            self.agent_changed();
            return;
        }
        let provider = self.agent.settings.provider.expect("set up");
        let model = self.agent.settings.model_for(provider);
        // A conversation stays on one provider and model.
        if self.agent.chat.provider != provider || self.agent.chat.model != model {
            self.agent.new_chat(provider, model);
        }
        if !self.agent.settings.told.contains(&provider) {
            self.agent.settings.told.push(provider);
            self.agent.save_settings();
            self.agent.add_row(
                RowKind::Notice,
                format!("What the agent reads (pages, your tabs, history it searches) is sent to {} to run it.", provider.company()),
                "",
            );
        }
        if self.agent.chat.title.is_empty() {
            self.agent.chat.title = policy::short(&text, 48);
        }
        self.agent.add_row(RowKind::User, &text, "");
        let tab = tab.or(self.active).filter(|&t| self.tab(t).is_some() && !self.agent.is_signin_tab(t));
        self.agent.tab = tab;
        let context = match tab.and_then(|t| self.tab(t)) {
            Some(t) => tab_context(t.id, &t.url, &t.title, self.agent.grants.blocked(&t.url)),
            None => String::new(),
        };
        let mut message = std::mem::take(&mut self.agent.pending).join("\n\n");
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        message.push_str(&text);
        message.push_str(&context);
        self.agent.checkpoint = self.agent.chat.history.len();
        self.agent.chat.history.push(Item::User(message));
        self.agent.steps = 0;
        self.agent.started = Some(Instant::now());
        self.agent.last_run = None;
        self.send_request();
    }

    fn send_request(&mut self) {
        let a = &mut self.agent;
        let Some(provider) = a.settings.provider else { return self.finish_run() };
        let auth = match provider {
            Provider::Anthropic => a.keys.get(creds::ANTHROPIC_KEY).cloned().map(Auth::Key),
            Provider::OpenAi => a.keys.get(creds::OPENAI_KEY).cloned().map(Auth::Key),
            Provider::ChatGpt => a.tokens.clone().map(Auth::ChatGpt),
        };
        let Some(auth) = auth else {
            a.add_row(RowKind::Error { link: Some(("Set up".into(), "#setup".into())) }, "The agent isn't set up.", "");
            return self.finish_run();
        };
        if !self.mcp_tools_ready() {
            return;
        }
        let a = &mut self.agent;
        let model = a.chat.model.clone();
        let connected = a.chat.mcp_tools();
        let system = agent::system_prompt(provider.company(), !connected.is_empty(), connected.iter().any(|t| t.server == agent::google::ID));
        let body = match provider {
            Provider::Anthropic => {
                let mut tools = actions::anthropic_tools();
                tools.extend(mcp::anthropic_tools(connected));
                anthropic::body(&model, &a.settings.effort, &system, &tools, &a.chat.history)
            }
            _ => {
                let mut body = openai::body(&model, &system, &actions::openai_tools(), &a.chat.history);
                if let Some(list) = body["tools"].as_array_mut() {
                    list.extend(mcp::openai_namespaces(connected));
                }
                body
            }
        };
        a.run += 1;
        a.cancel = Arc::new(AtomicBool::new(false));
        a.phase = Phase::Thinking;
        a.live_text.clear();
        a.live_note.clear();
        a.live_tool.clear();
        let job = Job { run: a.run, provider, model, body: body.to_string(), auth, cancel: a.cancel.clone() };
        worker::spawn(job, post_from_worker);
        self.host.set_timer(TIMER_AGENT, TICK_MS);
        self.agent_changed();
    }

    pub(super) fn on_worker(&mut self, ev: WorkerEvent) {
        match ev {
            WorkerEvent::Live { run, live } if run == self.agent.run && self.agent.phase == Phase::Thinking => {
                match live {
                    Live::Text(t) => self.agent.live_text.push_str(&t),
                    Live::Note(n) => self.agent.live_note = n,
                    Live::Tool(name) => {
                        let connected = mcp::find(self.agent.chat.mcp_tools(), &name).map(|t| format!("{} · {}", t.server_name, t.title));
                        let label = connected.unwrap_or_else(|| actions::find(&name).map_or(name.as_str(), |a| a.label).to_string());
                        self.agent.live_tool = label;
                        self.ui_dirty = true;
                    }
                }
                self.agent.dirty = true;
            }
            WorkerEvent::Live { .. } => {}
            WorkerEvent::Turn { run, result } if run == self.agent.run && self.agent.phase == Phase::Thinking => self.on_turn(result),
            WorkerEvent::Turn { .. } => {}
            WorkerEvent::Tokens(t) => {
                if let Err(e) = creds::save(creds::CHATGPT, &t.to_json()) {
                    log(&format!("couldn't save refreshed tokens: {e}"));
                }
                self.agent.tokens = Some(t);
            }
            WorkerEvent::SignedOut => {
                creds::delete(creds::CHATGPT);
                self.agent.tokens = None;
                self.agent.setup_error = "Your ChatGPT sign-in ended. Sign in again.".into();
                self.agent.dirty = true;
            }
            WorkerEvent::SignIn(result) => self.on_sign_in(result),
            WorkerEvent::Mcp(ev) => self.on_mcp(ev),
            WorkerEvent::Models { provider, models } => {
                if provider == Provider::ChatGpt {
                    let current = self.agent.settings.model_for(provider);
                    if !models.iter().any(|(m, _)| *m == current) {
                        if let Some((first, _)) = models.first() {
                            self.agent.settings.set_model(provider, first);
                            self.agent.save_settings();
                        }
                    }
                    self.agent.chatgpt_models = models;
                    self.agent.dirty = true;
                }
            }
        }
    }

    fn on_turn(&mut self, result: Result<Turn, ProviderError>) {
        let a = &mut self.agent;
        a.live_text.clear();
        a.live_note.clear();
        a.live_tool.clear();
        let turn = match result {
            Ok(t) => t,
            Err(ProviderError::Cancelled) => return,
            Err(e) => return self.agent_error(e),
        };
        let empty = turn.raw.as_array().is_some_and(Vec::is_empty) || turn.raw.is_null();
        match turn.stop {
            Stop::Refusal(category) => {
                // Not kept: the conversation goes back to before this task's message, so the
                // next message doesn't carry it.
                let cut = a.checkpoint.min(a.chat.history.len());
                a.chat.history.truncate(cut);
                a.chat.open_calls.clear();
                a.chat.results.clear();
                let why = category.map(|c| format!(" ({c})")).unwrap_or_default();
                a.add_row(RowKind::Error { link: None }, format!("The model declined to do this{why}."), "");
                self.finish_run();
            }
            Stop::MaxTokens if !turn.calls.is_empty() => {
                // Its tool calls may be cut off: not kept.
                a.add_row(RowKind::Error { link: None }, "The answer got too long and was cut off. Try asking for less at once.", "");
                self.finish_run();
            }
            Stop::Paused => {
                if !empty {
                    a.chat.history.push(Item::Assistant(turn.raw));
                }
                self.send_request();
            }
            _ if !turn.calls.is_empty() => {
                a.chat.history.push(Item::Assistant(turn.raw));
                if !turn.text.trim().is_empty() {
                    a.add_row(RowKind::Text, turn.text.trim(), "");
                }
                a.chat.open_calls = turn.calls.iter().map(|c| c.id.clone()).collect();
                a.chat.results.clear();
                a.queue = turn.calls.into_iter().collect();
                a.phase = Phase::Acting;
                self.agent_changed();
                self.next_call();
            }
            stop => {
                if !empty {
                    a.chat.history.push(Item::Assistant(turn.raw));
                }
                if !turn.text.trim().is_empty() {
                    a.add_row(RowKind::Text, turn.text.trim(), "");
                }
                if stop == Stop::MaxTokens {
                    a.add_row(RowKind::Notice, "The answer was cut off.", "");
                }
                if !a.pending.is_empty() {
                    self.push_pending();
                    return self.send_request();
                }
                self.finish_run();
            }
        }
    }

    fn agent_error(&mut self, e: ProviderError) {
        let link = match &e {
            ProviderError::UsageLimit => Some(("See your usage".to_string(), openai::USAGE_URL.to_string())),
            ProviderError::Auth(_) => Some(("Set up again".to_string(), "#setup".to_string())),
            _ => None,
        };
        self.agent.add_row(RowKind::Error { link }, e.message(), "");
        self.finish_run();
    }

    fn push_pending(&mut self) {
        if !self.agent.pending.is_empty() {
            let text = std::mem::take(&mut self.agent.pending).join("\n\n");
            self.agent.chat.history.push(Item::User(text));
        }
    }

    /// Run the next tool call of the turn, or send the results back once all are in.
    pub(super) fn next_call(&mut self) {
        loop {
            if self.agent.phase == Phase::Idle || self.agent.op.is_some() || self.agent.ask.is_some() || self.agent.mcp_call.is_some() {
                return;
            }
            let Some(call) = self.agent.queue.pop_front() else {
                self.agent.chat.close_calls("No result.");
                self.push_pending();
                return self.send_request();
            };
            self.agent.steps += 1;
            if self.agent.steps > MAX_STEPS {
                self.agent.queue.clear();
                self.agent.chat.close_calls("Not run: the step limit for one message was reached. Tell the user what's done so far.");
                self.agent.add_row(RowKind::Notice, format!("Stopped after {MAX_STEPS} steps. Send a message to keep going."), "");
                return self.finish_run();
            }
            let input = call.input.clone().unwrap_or(Value::Null);
            let (running, done) = tools::phrases(self, &call.name, &input);
            let row = self.agent.add_row(RowKind::Step { state: StepState::Running, undo: false }, running, "");
            self.agent.done_text.insert(row, done);
            self.agent.phase = Phase::Acting;
            self.agent_changed();
            if self.start_call(call, row) {
                return;
            }
        }
    }

    /// A call has its result: record it for the model and show it on its row.
    pub(super) fn finish_call(&mut self, call_id: &str, row: u64, outcome: Outcome) {
        let a = &mut self.agent;
        let done_text = a.done_text.remove(&row);
        let (result, state, detail, text, undo) = match outcome {
            Outcome::Ok(d) => (
                ToolResult { call_id: call_id.into(), output: d.output, is_error: false },
                StepState::Done,
                d.detail,
                d.text.or(done_text),
                d.undo,
            ),
            Outcome::Failed(m) => (ToolResult::error(call_id, m.clone()), StepState::Failed, m, None, None),
            Outcome::Declined(m) => (ToolResult::error(call_id, m), StepState::Declined, String::new(), None, None),
        };
        let has_undo = undo.is_some();
        if let Some(u) = undo {
            a.undo.insert(row, u);
        }
        if let Some(r) = a.row_mut(row) {
            r.kind = RowKind::Step { state, undo: has_undo };
            r.detail = policy::short(&detail, 200);
            if let Some(t) = text {
                r.text = t;
            }
        }
        a.chat.add_result(result);
        self.agent_changed();
    }

    /// Ask the user before a call runs. Returns true (the call waits).
    pub(super) fn agent_ask(&mut self, call: ToolCall, row: u64, approval: Approval, tab: Option<TabId>) -> bool {
        self.agent.ask = Some(Ask { call, row, approval, tab });
        self.agent.phase = Phase::Asking;
        self.agent.dock_until = None;
        self.agent_changed();
        true
    }

    fn approve(&mut self, id: u64, answer: Answer) {
        if self.agent.ask.as_ref().is_none_or(|a| a.row != id) {
            return;
        }
        let ask = self.agent.ask.take().expect("checked above");
        self.agent.phase = Phase::Acting;
        self.agent_changed();
        let declined = match &ask.approval {
            Approval::Site { origin } => {
                let rules = self.agent.grants.rules.clone();
                let declined = self.agent.answer_site(origin, answer);
                if self.agent.grants.rules != rules {
                    self.agent.save_settings();
                }
                declined
            }
            _ if !answer.yes() => Some(NO.to_string()),
            Approval::McpServer { server, every: false, .. } if answer == Answer::Task => {
                self.agent.grants.mcp_chat.insert(server.clone());
                None
            }
            Approval::Url { url } => {
                self.agent.grants.seen.insert(policy::link_key(url).to_string());
                None
            }
            _ => None,
        };
        match declined {
            None => {
                if self.run_approved(ask.call, ask.row, ask.approval) {
                    return;
                }
            }
            Some(msg) => self.finish_call(&ask.call.id, ask.row, Outcome::Declined(msg)),
        }
        self.next_call();
    }

    fn undo_step(&mut self, row: u64) {
        let Some(undo) = self.agent.undo.remove(&row) else { return };
        self.apply_undo(undo);
        let mut what = String::new();
        if let Some(r) = self.agent.row_mut(row) {
            if let RowKind::Step { state, .. } = r.kind {
                r.kind = RowKind::Step { state, undo: false };
            }
            r.detail = "Undone".into();
            what = r.text.clone();
        }
        // The model should know, with the next request.
        self.agent.pending.push(format!("(The user undid this step: {what}.)"));
        self.agent_changed();
    }

    /// Esc: "Not now" to a question on screen, otherwise stop.
    pub(super) fn agent_escape(&mut self) {
        match self.agent.ask.as_ref().map(|a| a.row) {
            Some(id) => self.approve(id, Answer::No),
            None => self.stop_agent("Stopped."),
        }
    }

    /// Esc, the Stop button, or something that ends the task.
    pub(super) fn stop_agent(&mut self, note: &str) {
        if !self.agent.busy() {
            return;
        }
        self.agent.cancel.store(true, Ordering::Relaxed);
        self.agent.run += 1;
        if let Some(op) = self.agent.op.take() {
            self.finish_call(&op.call.id, op.row, Outcome::Failed("Stopped by the user.".into()));
        }
        if let Some(ask) = self.agent.ask.take() {
            self.finish_call(&ask.call.id, ask.row, Outcome::Declined("Stopped by the user.".into()));
        }
        if let Some((id, row)) = self.agent.mcp_call.take() {
            self.finish_call(&id, row, Outcome::Failed("Stopped by the user.".into()));
        }
        self.agent.queue.clear();
        self.agent.chat.close_calls("The user stopped the agent before this ran.");
        self.push_pending();
        self.agent.add_row(RowKind::Note, note, "");
        self.finish_run();
    }

    fn finish_run(&mut self) {
        let tab = self.agent.tab;
        let a = &mut self.agent;
        a.end_task();
        a.phase = Phase::Idle;
        a.queue.clear();
        a.op = None;
        a.ask = None;
        a.mcp_call = None;
        a.tools_wait = None;
        a.live_text.clear();
        a.live_note.clear();
        a.live_tool.clear();
        if let Some(start) = a.started.take() {
            a.last_run = Some((a.steps, start.elapsed().as_secs()));
        }
        a.dock_text = a
            .chat
            .rows
            .iter()
            .rev()
            .find(|r| matches!(r.kind, RowKind::Text | RowKind::Error { .. } | RowKind::Note | RowKind::Notice))
            .map(|r| policy::short(r.text.lines().next().unwrap_or_default(), 90))
            .unwrap_or_else(|| "Done.".into());
        a.dock_until = Some(Instant::now() + DOCK_LINGER);
        AGENT_BUSY.set(false);
        self.host.kill_timer(TIMER_AGENT);
        if let Some(t) = tab {
            self.hide_pointer(t);
        }
        self.agent_changed();
    }

    // ------------------------------------------------------------ the page side

    pub(super) fn on_script(&mut self, req: u64, result: Result<String, String>) {
        if req == 0 || self.agent.op.as_ref().is_none_or(|op| op.req != req) {
            return;
        }
        if !self.op_result(result) {
            self.next_call();
        }
        self.agent_changed();
    }

    /// Carry on after something that happened outside a call's own events.
    fn agent_continue(&mut self) {
        if self.agent.op.is_some() {
            if !self.advance() {
                self.next_call();
            }
        } else if self.agent.phase == Phase::Acting && self.agent.ask.is_none() {
            self.next_call();
        }
    }

    pub(super) fn agent_tick(&mut self) {
        if !self.agent.busy() {
            self.host.kill_timer(TIMER_AGENT);
            return;
        }
        if self.agent.op.is_some() {
            self.agent_continue();
        }
        // A chat's first request gave up waiting for a server's listing.
        if self.agent.tools_wait.is_some_and(|until| Instant::now() >= until) && self.agent.phase == Phase::Thinking {
            self.send_request();
        }
    }

    pub(super) fn on_tab_loaded_for_agent(&mut self, id: TabId) {
        if self.agent.op.as_ref().is_some_and(|o| o.tab == id && matches!(o.stage, Stage::Load)) {
            self.agent.kick = true;
        }
        // The new tab page gets its tiles.
        if let Some(view) = self.tab(id).and_then(|t| t.view.clone()) {
            if view.state().url.as_deref() == Some(NEW_TAB_URL) {
                view.post_json(&self.new_tab_tiles().to_string());
            }
        }
    }

    /// A tab closed or unloaded.
    pub(super) fn agent_tab_gone(&mut self, id: TabId) {
        if self.agent.is_signin_tab(id) {
            if let Some(s) = self.agent.signin.as_mut() {
                // The tab is going already.
                s.tab = None;
            }
            self.cancel_sign_in();
        }
        if self.agent.op.as_ref().is_some_and(|o| o.tab == id) {
            let op = self.agent.op.take().expect("checked above");
            self.finish_call(&op.call.id, op.row, Outcome::Failed("The tab was closed.".into()));
            self.agent.kick = true;
        }
        if self.agent.tab == Some(id) {
            self.agent.tab = None;
            self.agent.dirty = true;
        }
    }
}

/// The tab the user asked from, as the first message says it. A tab on a site with No access
/// is named only by its origin.
fn tab_context(id: TabId, url: &str, title: &str, blocked: bool) -> String {
    if url == NEW_TAB_URL || url.is_empty() {
        format!("\n\n(The user is on tab {id}, a new tab page.)")
    } else if blocked {
        format!("\n\n(The user is on tab {id}, on {}, a site the agent has no access to.)", policy::origin_of(url))
    } else {
        format!("\n\n{}", agent::page_block(url, title, &format!("The tab the user is on: tab {id}.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn agent() -> AgentUi {
        let mut a = AgentUi::load();
        // Not the profile's own rules or servers.
        a.grants = Grants::default();
        a.settings.mcp_servers.clear();
        a
    }

    #[test]
    fn site_answers_store_or_scope() {
        let mut a = agent();
        let o = "https://www.shop.com";
        // Once: runs, nothing kept.
        assert_eq!(a.answer_site(o, Answer::Once), None);
        assert!(a.grants.rules.is_empty() && a.grants.task_sites.is_empty());
        assert_eq!(a.grants.level(o), None);
        // Only this task: runs, kept for the task.
        assert_eq!(a.answer_site(o, Answer::Task), None);
        assert!(a.grants.task_sites.contains(o));
        assert!(a.grants.rules.is_empty());
        assert_eq!(policy::check_page(o, "Click", &Default::default(), &a.grants, false), policy::Decision::Run);
        // ...and ends with it.
        a.end_task();
        assert!(a.grants.task_sites.is_empty());
        assert!(matches!(policy::check_page(o, "Click", &Default::default(), &a.grants, false), policy::Decision::Ask(_)));
        // Always: saved as Can act for exactly this origin.
        assert_eq!(a.answer_site(o, Answer::Always), None);
        assert_eq!(a.grants.rules, vec![policy::Rule { site: o.into(), level: policy::Level::Act }]);
        a.end_task();
        assert_eq!(a.grants.level(o), Some(policy::Level::Act));
        assert_eq!(a.grants.level("https://other.shop.com"), None);
        // Never: No access for the whole site, the call declined.
        let msg = a.answer_site(o, Answer::Never);
        assert_eq!(msg.as_deref(), Some("The user blocked the agent on shop.com."));
        assert_eq!(a.grants.level(o), Some(policy::Level::Blocked));
        assert_eq!(a.grants.level("https://other.shop.com"), Some(policy::Level::Blocked));
        assert_eq!(a.grants.rules, vec![policy::Rule { site: "shop.com".into(), level: policy::Level::Blocked }], "the narrower Allow is gone");
        // No: declined, nothing kept.
        let mut b = agent();
        assert!(b.answer_site(o, Answer::No).is_some());
        assert!(b.grants.rules.is_empty() && b.grants.task_sites.is_empty());
    }

    #[test]
    fn a_new_chat_ends_the_task_grants() {
        let mut a = agent();
        a.answer_site("https://a.com", Answer::Task);
        a.new_chat(Provider::Anthropic, "m".into());
        assert!(a.grants.task_sites.is_empty());
    }

    #[test]
    fn the_first_message_names_a_blocked_tab_by_origin_only() {
        let c = tab_context(4, "https://mybank.com/accounts/123", "Balance: 5,000", true);
        assert_eq!(c, "\n\n(The user is on tab 4, on https://mybank.com, a site the agent has no access to.)");
        let c = tab_context(4, "https://news.example/a", "Story", false);
        assert!(c.contains("<page url=\"https://news.example/a\" title=\"Story\">"));
        assert!(tab_context(1, NEW_TAB_URL, "", true).contains("new tab page"));
    }

    #[test]
    fn approve_messages() {
        let m = |v: Value| Answer::from_message(&v);
        assert_eq!(m(json!({ "answer": "once" })), Answer::Once);
        assert_eq!(m(json!({ "answer": "task" })), Answer::Task);
        assert_eq!(m(json!({ "answer": "always" })), Answer::Always);
        assert_eq!(m(json!({ "answer": "never" })), Answer::Never);
        assert_eq!(m(json!({ "answer": "no" })), Answer::No);
        assert_eq!(m(json!({ "answer": "sure" })), Answer::No);
        // The first form.
        assert_eq!(m(json!({ "yes": true })), Answer::Always);
        assert_eq!(m(json!({ "yes": false })), Answer::No);
        assert_eq!(m(json!({})), Answer::No);
        assert!(Answer::Once.yes() && Answer::Task.yes() && Answer::Always.yes() && !Answer::Never.yes() && !Answer::No.yes());
    }

    #[test]
    fn script_names_are_identifiers() {
        let a = AgentUi::load();
        assert!(a.script_id.starts_with("_ag"));
        assert!(a.script_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        assert_ne!(a.script_id, AgentUi::load().script_id);
    }
}
