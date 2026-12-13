//! Tasks (spec 08): several at once, each with its own conversation, tabs, questions, budget,
//! pause and Stop, running while the panel is closed.
//!
//! Everything one run needs is in a `Task`. `AgentUi` keeps what's shared (the panel and dock,
//! settings, keys, site rules, counters) and one task *current*, in `AgentUi::t`: the loop's
//! code (`agent_run.rs`, `tools.rs`, `steer.rs`, `files.rs`…) always works on `self.agent.t`.
//! Between events the current task is the focused one: the panel shows it and the composer
//! talks to it. An event for another task (a worker turn, found by its run; a script result, by
//! its request; a tab event, by the tab) is handled inside `Browser::with_task`, which makes that
//! task current for the call and puts the previous one back after.
//!
//! What later specs build on: `Browser::start_task(Start)` starts a task (a sub-agent (09) with
//! a `parent`, a routine (19) or an outside agent (21) with an `origin`, `unattended` when
//! nobody is there to answer); `Browser::with_task(id, f)` runs `f` with that task current;
//! `Browser::stop_task(id, note)`; `AgentUi::task(id)` / `tasks_iter()` to look; and
//! `Host::notify(title, body, task)` to tell the user.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{AgentTab, AgentUi, Ask, Phase, metrics::RunMetrics, steer};
use crate::{
    agent::{
        Chat, RowKind, StepState,
        budget::Budget,
        chats,
        fanout::Fanout,
        policy::{self, Grants},
        research::{self, Research},
        screen::Watch,
        types::{Item, ToolCall},
    },
    browser::{
        Browser, TabId,
        context::{Context, SpaceId},
        tools::{Op, Undo},
    },
};

pub(in crate::browser) type TaskId = u64;

/// Tasks acting at once; a fifth waits ("Waiting to start") until one ends.
pub(in crate::browser) const MAX_RUNNING_TASKS: usize = 4;
/// Tabs background tasks own, across all tasks.
pub(in crate::browser) const MAX_AGENT_TABS: usize = 12;
/// A finished task's tabs stay this long, then close quietly.
pub(in crate::browser) const AGENT_TAB_LINGER: Duration = Duration::from_secs(15 * 60);
/// How long the dock says "Started in the background".
pub(in crate::browser) const STARTED_BG: Duration = Duration::from_secs(4);
/// Finished tasks kept in this run's list besides the running ones (their chats are saved).
const MAX_DONE_TASKS: usize = 20;

pub(in crate::browser) const NOT_ON_SCREEN: &str =
    "This task runs in the background and can't change what's on screen. Pass tab_id to work in a tab without showing it.";
pub(in crate::browser) const USERS_TAB: &str = "That's the user's tab; open your own with open_tab.";
pub(in crate::browser) const NO_TAB_YET: &str = "Open a tab with open_tab first.";
pub(in crate::browser) const TOO_MANY_TABS: &str = "Too many agent tabs are open. Close one you're done with (close_tab) first.";
pub(in crate::browser) const WAITING_NOTE: &str = "Waiting to start: other tasks are running.";

/// Who started a task. Routines (19) add theirs.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::browser) enum Origin {
    /// The user: the panel, the command bar, the new tab page, a page.
    User,
    /// A routine's run (19), by the routine's id.
    Routine(String),
    /// An app on this computer (21), by the name it gave (unverified). `direct`: it calls the
    /// tools itself over MCP, on connection `conn` (the task is its session); otherwise it
    /// handed a whole task to the agent (`run_task`, `browser --task`).
    App { name: String, conn: u64, direct: bool },
}

impl Origin {
    pub fn name(&self) -> &'static str {
        match self {
            Origin::User => "user",
            Origin::Routine(_) => "routine",
            Origin::App { .. } => "app",
        }
    }

    /// The app that started it, if one did.
    pub fn app(&self) -> Option<&str> {
        match self {
            Origin::App { name, .. } => Some(name),
            Origin::User | Origin::Routine(_) => None,
        }
    }

    /// An app calling the tools itself: its connection and name.
    pub fn direct_app(&self) -> Option<(u64, &str)> {
        match self {
            Origin::App { name, conn, direct: true } => Some((*conn, name)),
            _ => None,
        }
    }
}

pub(in crate::browser) use crate::agent::types::RunOutcome as End;

/// What the user was last told about a task (one notification per task per event).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::browser) enum Told {
    Done,
    /// The question with this row id.
    Needs(u64),
}

/// The grants that belong to one task (spec 08: "seen links" and "named hosts" stay per task,
/// so one task's reading can't open addresses for another; likewise "Only this task", "Allow
/// for this chat" and uploads). Site rules and switches are shared.
///
/// They're kept here while the task isn't current; while it is, they're in `AgentUi::grants`
/// (where `policy` reads them), and this is empty. `AgentUi::switch` moves them.
#[derive(Default, Debug)]
pub(in crate::browser) struct TaskGrants {
    task_sites: BTreeSet<String>,
    seen: HashSet<String>,
    user_hosts: HashSet<String>,
    mcp_chat: BTreeSet<String>,
    uploads: HashSet<String>,
    /// Sign-ins allowed for this task, and its sign-in question's state (15).
    vault: super::sign_in::TaskVault,
}

impl TaskGrants {
    /// Trade places with the per-task part of `g`.
    fn swap(&mut self, g: &mut Grants) {
        std::mem::swap(&mut self.task_sites, &mut g.task_sites);
        std::mem::swap(&mut self.seen, &mut g.seen);
        std::mem::swap(&mut self.user_hosts, &mut g.user_hosts);
        std::mem::swap(&mut self.mcp_chat, &mut g.mcp_chat);
        std::mem::swap(&mut self.uploads, &mut g.uploads);
    }
}

/// One task: a conversation and its run.
pub(in crate::browser) struct Task {
    pub id: TaskId,
    pub chat: Chat,
    /// The chat changed since it was last saved.
    pub chat_dirty: bool,
    pub chat_version: u64,
    /// The version captured by the last queued snapshot, and the writer's revision.
    pub chat_queued: Option<(u64, u64)>,
    pub chat_saved: u64,
    pub saved_at: Instant,
    /// Its model request's number, unique across tasks (`AgentUi::new_run`), so a worker event
    /// finds its task; anything from a run that was stopped is ignored.
    pub run: u64,
    pub cancel: Arc<AtomicBool>,
    pub phase: Phase,
    /// Runs without changing what's on screen, in tabs of its own.
    pub background: bool,
    pub origin: Origin,
    /// The task that started it (09).
    pub parent: Option<TaskId>,
    /// Nobody is there to answer questions (19, 21); a question waits for the user regardless.
    pub unattended: bool,
    /// The space that was current when it started: its tabs go in that space's Agent group.
    pub space: SpaceId,
    /// The tab it works in.
    pub tab: Option<TabId>,
    /// A tab chosen in the panel never falls back to the active tab if it goes away.
    pub explicit_target: bool,
    /// Tabs it opened or kept working in when it moved to the background.
    pub tabs: BTreeSet<TabId>,
    /// The tab whose page shows the agent's edge glow (until it navigates).
    pub glow_tab: Option<TabId>,
    pub queue: VecDeque<ToolCall>,
    pub op: Option<Op>,
    pub ask: Option<Ask>,
    /// How many steps this message may still take before checking in (06).
    pub budget: Budget,
    /// The calls running or queued: (tool, input), to spot one going in circles.
    pub calls: HashMap<String, (String, String)>,
    /// The model's last word on what it's doing, for the check-in.
    pub note: String,
    /// Sites whose notes this chat has been given (17).
    pub memory_hosts: HashSet<String>,
    /// Where this task's rows start, for what the user typed in it.
    pub task_rows: usize,
    pub started: Option<Instant>,
    /// When its last run ended, and how.
    pub ended: Option<Instant>,
    pub end: End,
    pub end_reason: String,
    pub unknown_effects: usize,
    pub verifying_effects: bool,
    pub finalizing: Option<super::Finalizing>,
    /// Exclusive history boundary of an in-flight rolling summary, and when to try again.
    pub compacting: Option<usize>,
    pub compact_after: usize,
    /// Save acknowledgment required before the current model turn may dispatch calls.
    pub dispatch_after_save: Option<(u64, Instant)>,
    /// What the dock says once it's done ("Done. Two options found.").
    pub outcome: String,
    /// The history's length before this task's message (a refused task is taken back to it).
    pub checkpoint: usize,
    /// The last run's steps and seconds, for "5 steps · 24 s".
    pub last_run: Option<(u32, u64)>,
    pub(super) metrics: RunMetrics,
    pub live_text: String,
    pub live_note: String,
    pub live_tool: String,
    pub undo: HashMap<u64, Undo>,
    pub done_text: HashMap<u64, String>,
    /// Messages sent while it works (and notes like "the user undid…"), sent with the next request.
    pub pending: Vec<String>,
    /// Send now, pausing while the user uses the tab, and hand-offs (07).
    pub(in crate::browser::agent_run) steer: steer::Steer,
    /// A connected tool's call under way (its call id and row).
    pub mcp_call: Option<(String, u64)>,
    /// A chat's first request is waiting (until then) for its servers' listings.
    pub tools_wait: Option<Instant>,
    /// The chips shown under a user message in the transcript, by row.
    pub chips: HashMap<u64, Vec<Value>>,
    /// What screening for injected instructions remembers (11).
    pub watch: Watch,
    /// Its own grants while it isn't current (see `TaskGrants`).
    pub grants: TaskGrants,
    pub told: Option<Told>,
    /// Its `run_in_parallel` call under way (09): it's the parent of the workers it started.
    pub fanout: Option<Box<Fanout>>,
    /// Fan-outs that ended, as their step rows list them, by row.
    pub fanouts: HashMap<u64, Value>,
    /// Why the target of its question on screen is sensitive ("purchase"…), for a worker's batch.
    pub sensitive: Option<String>,
    /// Runs with a separate sign-in (16): its tabs open in a temporary profile of its own, so it
    /// never changes the user's sessions.
    pub separate: bool,
    /// That temporary profile, once its first tab opens.
    pub own_profile: Option<crate::browser::ProfileId>,
    /// A research reader's pages (20), to check its claims against.
    pub pages: research::Pages,
}

impl Task {
    pub fn new(id: TaskId, chat: Chat) -> Task {
        Task {
            id,
            chat,
            chat_dirty: false,
            chat_version: 0,
            chat_queued: None,
            chat_saved: 0,
            saved_at: Instant::now(),
            run: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            phase: Phase::Idle,
            background: false,
            origin: Origin::User,
            parent: None,
            unattended: false,
            space: 0,
            tab: None,
            explicit_target: false,
            tabs: BTreeSet::new(),
            glow_tab: None,
            queue: VecDeque::new(),
            op: None,
            ask: None,
            budget: Budget::default(),
            calls: HashMap::new(),
            note: String::new(),
            memory_hosts: HashSet::new(),
            task_rows: 0,
            started: None,
            ended: None,
            end: End::Completed,
            end_reason: String::new(),
            unknown_effects: 0,
            verifying_effects: false,
            finalizing: None,
            compacting: None,
            compact_after: 0,
            dispatch_after_save: None,
            outcome: String::new(),
            checkpoint: 0,
            last_run: None,
            metrics: RunMetrics::default(),
            live_text: String::new(),
            live_note: String::new(),
            live_tool: String::new(),
            undo: HashMap::new(),
            done_text: HashMap::new(),
            pending: Vec::new(),
            steer: steer::Steer::default(),
            mcp_call: None,
            tools_wait: None,
            chips: HashMap::new(),
            watch: Watch::default(),
            grants: TaskGrants::default(),
            told: None,
            fanout: None,
            fanouts: HashMap::new(),
            sensitive: None,
            separate: false,
            own_profile: None,
            pages: research::Pages::default(),
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Busy and not waiting for a free slot: it counts against `MAX_RUNNING_TASKS`.
    pub fn acting(&self) -> bool {
        self.busy() && self.phase != Phase::Waiting
    }

    pub fn can_move_to_background(&self) -> bool {
        self.acting() && !self.background && self.parent.is_none() && matches!(self.origin, Origin::User)
    }

    fn move_to_background(&mut self) -> bool {
        if !self.can_move_to_background() {
            return false;
        }
        self.background = true;
        self.tabs.extend(self.tab);
        true
    }

    /// Waiting for the user: a question, or paused while they use its tab.
    pub fn needs_user(&self) -> bool {
        self.phase == Phase::Asking || (self.busy() && self.steer.paused.is_some())
    }

    /// While busy it holds the tab it works in and the tabs it opened: no other task acts there.
    pub fn holds(&self, tab: TabId) -> bool {
        self.busy() && (self.tab == Some(tab) || self.tabs.contains(&tab))
    }

    /// Nothing in it yet: no rows, not running.
    pub fn is_empty(&self) -> bool {
        !self.busy() && self.chat.rows.is_empty()
    }

    /// For the task list: "run", "needs", "paused", "waiting", "done", "stopped" or "failed".
    pub fn state(&self) -> &'static str {
        match self.phase {
            Phase::Waiting => "waiting",
            Phase::Asking => "needs",
            Phase::Idle if self.end == End::Completed => "done",
            Phase::Idle => self.end.name(),
            _ if self.steer.paused.is_some() => "paused",
            _ => "run",
        }
    }

    pub fn chat_changed(&mut self) {
        self.chat_dirty = true;
        self.chat_version += 1;
    }

    /// Navigation and reads can collect evidence about an interrupted write.
    pub fn may_write(&self, name: &str) -> bool {
        if let Some(action) = crate::actions::find(name) {
            return !matches!(action.risk, crate::actions::Risk::Read | crate::actions::Risk::Navigate);
        }
        crate::agent::mcp::find(self.chat.mcp_tools(), name).is_none_or(|tool| !tool.read_only)
    }

    pub fn restore_outcome(&mut self) {
        // Before outcomes were saved, only a restart row marked an interrupted chat.
        if self.chat.terminal.is_none()
            && let Some(row) = self.chat.rows.iter().rev().find(|r| matches!(r.kind, RowKind::Resume | RowKind::User))
            && row.kind == RowKind::Resume
        {
            self.chat.terminal = Some((End::Stopped, row.text.clone()));
        }
        if let Some((end, reason)) = &self.chat.terminal {
            self.end = *end;
            self.end_reason = reason.clone();
            self.outcome = if reason.is_empty() { end.label().into() } else { reason.clone() };
            self.unknown_effects = self.chat.unknown_effects;
        }
    }

    pub(super) fn can_resume(&self) -> bool {
        if self.busy() || self.chat.running || self.parent.is_some() || self.origin.direct_app().is_some() || self.chat.history.is_empty() {
            return false;
        }
        match self.chat.terminal {
            Some((End::Partial | End::Stopped, _)) => true,
            // A refusal before any progress rolls the request back. Don't resume a
            // previous, already answered question in its place.
            Some((End::Failed, _)) => !matches!(self.chat.history.last(), Some(Item::Assistant(_))),
            _ => false,
        }
    }

    pub fn run_rows(&self) -> &[crate::agent::Row] {
        &self.chat.rows[self.task_rows.min(self.chat.rows.len())..]
    }

    pub fn made_progress(&self) -> bool {
        self.unknown_effects > 0 || self.run_rows().iter().any(|r| matches!(r.kind, RowKind::Step { state: StepState::Done, .. }))
    }

    pub fn answer(&self) -> Option<&str> {
        self.run_rows().iter().rev().find(|r| r.kind == RowKind::Text).map(|r| r.text.as_str())
    }

    /// The step running now, short, for the sidebar and the list ("reading “Inbox”").
    pub fn current_step(&self) -> String {
        let running = self.chat.rows.iter().rev().find(|r| matches!(r.kind, RowKind::Step { state: StepState::Running, .. }));
        let text = match (running, self.phase) {
            (Some(r), _) if !r.detail.is_empty() => format!("{} · {}", r.text, r.detail),
            (Some(r), _) => r.text.clone(),
            (None, Phase::Thinking) if !self.live_tool.is_empty() => self.live_tool.clone(),
            (None, Phase::Thinking) => "thinking".into(),
            (None, Phase::Waiting) => "waiting to start".into(),
            _ => String::new(),
        };
        let mut chars = text.chars();
        match chars.next() {
            Some(c) => c.to_lowercase().chain(chars).collect(),
            None => text,
        }
    }

    /// Just started in the background: the dock says so for a moment.
    pub fn just_started_bg(&self, now: Instant) -> bool {
        self.background && self.busy() && self.started.is_some_and(|s| now.duration_since(s) < STARTED_BG)
    }
}

/// The tools a background task may not use: they change what's on screen (spec 08), or, for the
/// last four, the user's own tabs and spaces.
pub(in crate::browser) fn screen_refusal(tool: &str) -> Option<&'static str> {
    matches!(
        tool,
        "activate_tab"
            | "split_with"
            | "separate_split"
            | "switch_space"
            | "toggle_sidebar"
            | "set_sidebar_width"
            | "toggle_fullscreen"
            | "new_space"
            | "delete_space"
            | "reopen_closed_tab"
            | "clear_today"
    )
    .then_some(NOT_ON_SCREEN)
}

/// Whether to notify about a task that ended or needs the user: the window isn't focused, or
/// its tab isn't on screen and the panel isn't showing it.
pub(in crate::browser) fn should_notify(window_active: bool, tab_on_screen: bool, panel_shows_it: bool) -> bool {
    !window_active || (!tab_on_screen && !panel_shows_it)
}

impl AgentUi {
    /// Every task, the current one first.
    pub(in crate::browser) fn tasks_iter(&self) -> impl Iterator<Item = &Task> {
        std::iter::once(&self.t).chain(self.tasks.iter())
    }

    pub(in crate::browser) fn tasks_iter_mut(&mut self) -> impl Iterator<Item = &mut Task> {
        std::iter::once(&mut self.t).chain(self.tasks.iter_mut())
    }

    pub(in crate::browser) fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks_iter().find(|t| t.id == id)
    }

    pub(in crate::browser) fn task_mut(&mut self, id: TaskId) -> Option<&mut Task> {
        self.tasks_iter_mut().find(|t| t.id == id)
    }

    /// A new idle task holding `chat` (not current, not focused). Returns its id.
    pub(in crate::browser) fn add_task(&mut self, chat: Chat) -> TaskId {
        self.next_task += 1;
        let id = self.next_task;
        self.tasks.push(Task::new(id, chat));
        id
    }

    /// Make task `id` current: its grants go where the policy reads them, the previous task's
    /// go back into it. False if there's no such task.
    pub(in crate::browser) fn switch(&mut self, id: TaskId) -> bool {
        if self.t.id == id {
            return true;
        }
        let Some(i) = self.tasks.iter().position(|t| t.id == id) else { return false };
        self.t.grants.swap(&mut self.grants);
        self.vault.swap_task(&mut self.t.grants.vault, id);
        std::mem::swap(&mut self.t, &mut self.tasks[i]);
        self.t.grants.swap(&mut self.grants);
        self.vault.swap_task(&mut self.t.grants.vault, id);
        true
    }

    /// Make task `id` the one the panel shows (and current).
    pub(in crate::browser) fn focus(&mut self, id: TaskId) -> bool {
        if self.switch(id) {
            self.focused = id;
            self.dirty = true;
            return true;
        }
        false
    }

    /// Remove an idle task that isn't current.
    pub(in crate::browser) fn remove_task(&mut self, id: TaskId) {
        self.tasks.retain(|t| t.id != id || t.busy());
    }

    /// A fresh run number, unique across tasks.
    pub(in crate::browser) fn new_run(&mut self) -> u64 {
        self.next_run += 1;
        self.next_run
    }

    /// The current task's model request is ignored from here (Stop, Send now): it's cancelled
    /// and gets a new run number. Other tasks carry on.
    pub(in crate::browser) fn cancel_run(&mut self) {
        self.t.compacting = None;
        self.t.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        self.t.run = self.new_run();
    }

    /// The busy task a worker event with this run number is for.
    pub(in crate::browser) fn by_run(&self, run: u64) -> Option<TaskId> {
        self.tasks_iter().find(|t| t.busy() && t.run == run).map(|t| t.id)
    }

    /// The task waiting on this script or DevTools request.
    pub(in crate::browser) fn by_req(&self, req: u64) -> Option<TaskId> {
        if req == 0 {
            return None;
        }
        self.tasks_iter().find(|t| t.op.as_ref().is_some_and(|op| op.req == req)).map(|t| t.id)
    }

    /// The task with this chat.
    pub(in crate::browser) fn by_chat(&self, chat: u64) -> Option<TaskId> {
        self.tasks_iter().find(|t| t.chat.id == chat).map(|t| t.id)
    }

    /// The busy task holding tab `id`, if any.
    pub(in crate::browser) fn holder(&self, tab: TabId) -> Option<TaskId> {
        self.tasks_iter().find(|t| t.holds(tab)).map(|t| t.id)
    }

    /// The busy task working in tab `id` (its `tab`), if any.
    pub(in crate::browser) fn working_in(&self, tab: TabId) -> Option<&Task> {
        self.tasks_iter().find(|t| t.busy() && t.tab == Some(tab))
    }

    /// The tab a call of the current task acts on: the one it names, else the task's own
    /// (`own`, if that's still open), else, for a foreground task only, the active tab. Refused:
    /// a tab another busy task holds, and for a background task any tab it doesn't hold.
    pub(in crate::browser) fn tab_for_call(&self, asked: Option<TabId>, own: Option<TabId>, active: Option<TabId>) -> Result<TabId, String> {
        let t = &self.t;
        let id = match asked.or(own) {
            Some(id) => id,
            None if t.background => return Err(NO_TAB_YET.into()),
            None if t.explicit_target => return Err("The target tab is unavailable. Choose a tab to work in.".into()),
            None => active.ok_or("There's no tab to work in. Open one with open_tab.")?,
        };
        if self.tasks.iter().any(|o| o.holds(id)) {
            return Err(format!("Tab {id} is in use by another task. Open your own tab with open_tab."));
        }
        if t.background && t.tab != Some(id) && !t.tabs.contains(&id) {
            return Err(USERS_TAB.into());
        }
        Ok(id)
    }

    /// Every tab a busy task holds (kept awake, out of the archive, parked off screen).
    pub(in crate::browser) fn held_tabs(&self) -> Vec<TabId> {
        let mut out: Vec<TabId> = self.tasks_iter().filter(|t| t.busy()).flat_map(|t| t.tab.into_iter().chain(t.tabs.iter().copied())).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub(in crate::browser) fn any_busy(&self) -> bool {
        self.tasks_iter().any(Task::busy)
    }

    /// Tasks acting now (not waiting for a slot). A fan-out's workers (09) take no slot of their
    /// own: their parent's is the fan-out's one.
    pub(in crate::browser) fn running(&self) -> usize {
        self.tasks_iter().filter(|t| t.acting() && t.parent.is_none()).count()
    }

    /// The task to start next, if a slot is free: the one waiting longest.
    pub(in crate::browser) fn next_waiting(&self) -> Option<TaskId> {
        if self.running() >= MAX_RUNNING_TASKS {
            return None;
        }
        self.tasks_iter().filter(|t| t.phase == Phase::Waiting).map(|t| t.id).min()
    }

    /// What Esc stops (or answers "Not now" for): the task open in the panel when the panel has
    /// focus, otherwise the task working in the active tab. Never any other.
    pub(in crate::browser) fn escape_target(&self, panel_focused: bool, active: Option<TabId>) -> Option<TaskId> {
        if panel_focused {
            return self.task(self.focused).filter(|t| t.busy()).map(|t| t.id);
        }
        active.and_then(|tab| self.working_in(tab)).map(|t| t.id)
    }

    /// The task the dock shows: one that needs the user (the longest waiting first), else the
    /// one working in the tab on screen, else the latest running one, else the one that ended
    /// last (within `linger`). And how many others are running.
    pub(in crate::browser) fn dock_primary(&self, active: Option<TabId>, now: Instant, linger: Duration) -> (Option<TaskId>, usize) {
        // A worker (09) shows as its parent: its question is the parent's.
        let shown = |t: &Task| t.parent.unwrap_or(t.id);
        let needs = self.tasks_iter().filter(|t| t.needs_user()).map(shown).min();
        let here = active.and_then(|tab| self.working_in(tab)).map(shown);
        let latest = self.tasks_iter().filter(|t| t.busy() && t.parent.is_none()).map(|t| t.id).max();
        let ended = self
            .tasks_iter()
            .filter(|t| !t.busy() && t.parent.is_none() && t.ended.is_some_and(|e| now.duration_since(e) < linger))
            .max_by_key(|t| t.ended)
            .map(|t| t.id);
        let primary = needs.or(here).or(latest).or(ended);
        let others = self.tasks_iter().filter(|t| t.busy() && t.parent.is_none() && Some(t.id) != primary).count();
        (primary, others)
    }

    /// Forget tab `id` (it closed): no task works in it or holds it any more. Returns the tasks
    /// whose call in progress was on it.
    pub(in crate::browser) fn forget_tab(&mut self, id: TabId) -> Vec<TaskId> {
        let mut ops = Vec::new();
        for t in self.tasks_iter_mut() {
            if t.op.as_ref().is_some_and(|o| o.tab == id) {
                ops.push(t.id);
            }
            if t.tab == Some(id) {
                t.tab = None;
            }
            if t.glow_tab == Some(id) {
                t.glow_tab = None;
            }
            t.tabs.remove(&id);
        }
        ops
    }

    /// A new worker reads with what the current task (its parent) has seen and been allowed: the
    /// links it read, the hosts the user named, "Only this task" sites (09).
    pub(in crate::browser) fn inherit_grants(&mut self, child: TaskId) {
        let g = &self.grants;
        let (seen, hosts, sites) = (g.seen.clone(), g.user_hosts.clone(), g.task_sites.clone());
        if child == self.t.id {
            return;
        }
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == child) {
            t.grants.seen.extend(seen);
            t.grants.user_hosts.extend(hosts);
            t.grants.task_sites.extend(sites);
        }
    }

    /// "Only this task" for `origin`, given on one worker's question: for each of `tasks`.
    pub(in crate::browser) fn share_task_site(&mut self, tasks: &[TaskId], origin: &str) {
        for &id in tasks {
            if id == self.t.id {
                self.grants.task_sites.insert(origin.to_string());
            } else if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.grants.task_sites.insert(origin.to_string());
            }
        }
    }

    /// Keep this run's list short: empty tasks that aren't focused go, and finished ones beyond
    /// `MAX_DONE_TASKS` (oldest first; their chats are saved). A fan-out's workers (09) stay
    /// while their parent does, go with it, and don't count.
    pub(in crate::browser) fn prune_tasks(&mut self) {
        let focused = self.focused;
        self.tasks.retain(|t| t.id == focused || t.busy() || !t.chat.rows.is_empty());
        let mut done: Vec<TaskId> = self.tasks.iter().filter(|t| !t.busy() && t.id != focused && t.parent.is_none()).map(|t| t.id).collect();
        if done.len() > MAX_DONE_TASKS {
            done.sort_unstable();
            let drop: Vec<TaskId> = done[..done.len() - MAX_DONE_TASKS].to_vec();
            self.tasks.retain(|t| !drop.contains(&t.id));
        }
        let listed: Vec<TaskId> = self.tasks_iter().map(|t| t.id).collect();
        self.tasks.retain(|t| t.busy() || t.id == focused || t.parent.is_none_or(|p| listed.contains(&p)));
    }
}

/// How a task starts (`Browser::start_task`).
pub(in crate::browser) struct Start {
    pub text: String,
    /// What the model gets, if not what the user sees.
    pub sent: Option<String>,
    /// The tab the user asked from: a foreground task works in it; a background one gets it as
    /// context and opens its own.
    pub tab: Option<TabId>,
    /// What the message points at (mentions, a selection…).
    pub context: Vec<Context>,
    /// Add recent history that matches the message.
    pub history: bool,
    pub background: bool,
    pub origin: Origin,
    pub parent: Option<TaskId>,
    pub unattended: bool,
    /// A separate sign-in (16): a background task's tabs open in a temporary profile of its own.
    pub separate: bool,
    /// A research task (20): research's tools, plan first, read only.
    pub research: bool,
}

impl Start {
    pub fn new(text: &str, tab: Option<TabId>, context: Vec<Context>, background: bool) -> Start {
        Start {
            text: text.to_string(),
            sent: None,
            tab,
            context,
            history: false,
            background,
            origin: Origin::User,
            parent: None,
            unattended: false,
            separate: false,
            research: false,
        }
    }
}

impl Browser {
    /// Run `f` with task `id` current (everything in the loop works on `self.agent.t`), then
    /// put the previous one back: the focused one, if it was current (even if the focus moved
    /// meanwhile). None if there's no such task.
    pub(in crate::browser) fn with_task<R>(&mut self, id: TaskId, f: impl FnOnce(&mut Browser) -> R) -> Option<R> {
        let prev = self.agent.t.id;
        let was_focused = prev == self.agent.focused;
        if !self.agent.switch(id) {
            return None;
        }
        let r = f(self);
        let back = if was_focused { self.agent.focused } else { prev };
        if !self.agent.switch(back) {
            let focused = self.agent.focused;
            self.agent.switch(focused);
        }
        Some(r)
    }

    /// Start a new task (never added to the focused one). A background task runs in tabs of its
    /// own; the panel stays on what it shows. Returns its id, or None if it didn't start (the
    /// agent isn't set up: the text waits in the composer).
    pub(in crate::browser) fn start_task(&mut self, s: Start) -> Option<TaskId> {
        self.agent.ensure_creds();
        let text = s.text.trim();
        if text.is_empty() {
            return None;
        }
        let chat = if let Some(parent) = s.parent {
            let parent = &self.agent.task(parent)?.chat;
            let mut chat = Chat::new(chats::new_id(), parent.provider, parent.model.clone());
            chat.effort = parent.effort.clone();
            chat
        } else if let Some(provider) = self.agent.settings.provider.filter(|_| !self.agent.needs_setup()) {
            Chat::new(chats::new_id(), provider, self.agent.settings.model_for(provider))
        } else {
            // Setup first; the panel opens with the text in the composer.
            self.agent_start(text, s.tab, s.context, s.history);
            return None;
        };
        let id = self.agent.add_task(chat);
        let space = self.space;
        if let Some(t) = self.agent.task_mut(id) {
            t.background = s.background;
            t.origin = s.origin;
            t.parent = s.parent;
            t.unattended = s.unattended;
            t.space = space;
            // Only a background task: a foreground one works in the user's tab, in their profile.
            t.separate = s.separate && s.background;
            if s.research {
                t.chat.research = Some(Research::default());
            }
        }
        self.with_task(id, |b| b.agent_start_as(text, s.sent.as_deref(), AgentTab::FromTab(s.tab), s.context, s.history));
        if self.agent.task(id).is_none_or(Task::is_empty) {
            self.agent.remove_task(id);
            return None;
        }
        self.agent.dirty = true;
        self.ui_dirty = true;
        Some(id)
    }

    /// Stop task `id` (Esc, its Stop button, the list, the tab menu). Others carry on.
    pub(in crate::browser) fn stop_task(&mut self, id: TaskId, note: &str) {
        self.with_task(id, |b| b.stop_agent(note));
    }

    pub(super) fn background_task(&mut self, id: TaskId) {
        self.with_task(id, |b| {
            if !b.agent.t.move_to_background() {
                return;
            }
            b.agent.add_row(RowKind::Note, "Moved to background.", "");
            if let Some(tab) = b.agent.t.tab.filter(|id| b.visible_tabs().contains(id)) {
                // Switch to an ordinary tab outside the working split. Keep the work tab's
                // webview and its ownership intact so the same page can carry on off screen.
                let next = b.tabs.iter()
                    .filter(|t| t.space == b.space && t.owner.is_none() && b.agent.holder(t.id).is_none())
                    .filter(|t| !b.split.is_some_and(|split| split.has(tab) && split.has(t.id)))
                    .max_by_key(|t| (!t.unloaded(), t.last_active))
                    .map(|t| t.id);
                if let Some(next) = next {
                    b.activate(next);
                } else {
                    b.open_tab(super::NEW_TAB_URL.to_string(), true, Some(tab));
                }
            }
            b.agent_changed();
            b.resume_task();
        });
    }

    /// Stop all: every busy task.
    pub(in crate::browser) fn stop_all(&mut self) {
        let busy: Vec<TaskId> = self.agent.tasks_iter().filter(|t| t.busy()).map(|t| t.id).collect();
        for id in busy {
            self.stop_task(id, "Stopped.");
        }
    }

    /// New task: the panel shows a fresh one; one that's running carries on in the list.
    pub(in crate::browser) fn new_task(&mut self) {
        let p = self.agent.settings.provider.unwrap_or(self.agent.t.chat.provider);
        let model = self.agent.settings.model_for(p);
        if self.agent.t.is_empty() {
            self.agent.t.chat.provider = p;
            self.agent.t.chat.model = model;
        } else {
            let id = self.agent.add_task(Chat::new(chats::new_id(), p, model));
            self.agent.focus_task(id);
        }
        self.agent.prune_tasks();
        self.agent.focus_seq += 1;
        self.agent.dirty = true;
    }

    /// The panel's task list: every task of this run with something in it, newest first.
    pub(in crate::browser) fn tasks_json(&self) -> Value {
        let now = Instant::now();
        // Workers show in their parent's step row, not here (09).
        let mut list: Vec<&Task> = self.agent.tasks_iter().filter(|t| !t.is_empty() && t.parent.is_none()).collect();
        list.sort_by_key(|t| std::cmp::Reverse(t.id));
        let rows: Vec<Value> = list
            .into_iter()
            .map(|t| {
                let tab = t.tab.and_then(|id| self.tab(id)).map(|tab| {
                    let host = policy::parse_url(&tab.url).map(|u| u.host.trim_start_matches("www.").to_string()).unwrap_or_default();
                    json!({ "title": if tab.title.is_empty() { tab.url.as_str() } else { tab.title.as_str() }, "favicon": tab.favicon, "host": host })
                });
                json!({
                    "id": t.id,
                    "chatId": t.chat.id,
                    "title": if t.chat.title.is_empty() { "New task" } else { t.chat.title.as_str() },
                    "state": self.agent.list_state(t),
                    "step": t.current_step(),
                    "tab": tab,
                    "ended": t.ended.map(|e| now.duration_since(e).as_secs()),
                    "background": t.background,
                    "focused": t.id == self.agent.focused,
                    "origin": t.origin.name(),
                    "app": t.origin.app(),
                    "parent": t.parent,
                    "unattended": t.unattended,
                })
            })
            .collect();
        Value::Array(rows)
    }

    /// Tell the user a task ended or needs them, if they can't see it (`should_notify`); once per
    /// task and event (a question isn't told again while it waits).
    pub(in crate::browser) fn notify_task(&mut self, told: Told) {
        let t = &self.agent.t;
        if t.told == Some(told) {
            return;
        }
        // A worker never says it's done (its parent does); its question is its parent's (09).
        let parent = t.parent.and_then(|p| self.agent.task(p));
        if parent.is_some() && told == Told::Done {
            return;
        }
        let on_screen = t.tab.is_some_and(|tab| self.visible_tabs().contains(&tab));
        let shows = self.agent.open && (self.agent.focused == t.id || parent.is_some_and(|p| self.agent.focused == p.id));
        if !should_notify(self.host.window_active(), on_screen, shows) {
            return;
        }
        let title = parent.map_or(&t.chat.title, |p| &p.chat.title);
        let name = if title.is_empty() { "A task".to_string() } else { policy::short(title, 60) };
        let (title, body) = match told {
            Told::Done => {
                let status = match t.end {
                    End::Completed => "completed",
                    End::Partial => "partially completed",
                    End::Stopped => "stopped",
                    End::Failed => "failed",
                };
                (format!("{name} {status}"), t.outcome.clone())
            }
            Told::Needs(_) => {
                let what = t.ask.as_ref().map(|a| self.ask_json(a)["title"].as_str().unwrap_or_default().to_string()).unwrap_or_default();
                (format!("{name} needs you"), what)
            }
        };
        let id = parent.map_or(t.id, |p| p.id);
        self.agent.t.told = Some(told);
        // Without a click to come back (the taskbar flashed, the Dock icon bounced), coming back
        // to the window opens this task instead (`on_window_focus`).
        self.agent.attention = (!self.host.notify(&title, &body, id)).then_some(id);
    }

    /// A notification was clicked: the window comes forward with the panel on that task (and
    /// its question, if it has one).
    pub(in crate::browser) fn on_notification_click(&mut self, id: TaskId) {
        self.host.bring_to_front();
        self.agent.focus_task(id);
        self.set_agent_open(true);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        agent::{
            Row, chats,
            policy::{self, Level},
            types::{Item, Provider},
        },
        browser::{
            agent_run::{
                Answer,
                steer::{Pause, PauseBy},
                tests::agent,
            },
            tools::{Act, Stage},
        },
    };

    fn chat(title: &str) -> Chat {
        let mut c = Chat::new(chats::new_id(), Provider::Anthropic, "m".into());
        c.title = title.into();
        c.rows.push(Row { id: 1, kind: RowKind::User, text: title.into(), detail: String::new() });
        c
    }

    /// A busy task (not current) with a run number, working in `tab`.
    fn running(a: &mut AgentUi, title: &str, tab: Option<TabId>) -> TaskId {
        let id = a.add_task(chat(title));
        let run = a.new_run();
        let t = a.task_mut(id).unwrap();
        t.phase = Phase::Thinking;
        t.run = run;
        t.tab = tab;
        id
    }

    fn op(tab: TabId, req: u64) -> Op {
        let call = ToolCall { id: "c".into(), name: "read_page".into(), input: Ok(Value::Null) };
        Op { call, row: 1, tab, act: Act::Read, stage: Stage::Run, req, deadline: Instant::now(), text: None, undo: None, effect_dispatched: false }
    }

    #[test]
    fn resume_requires_an_idle_unfinished_model_task_with_history() {
        let mut a = agent();
        let t = &mut a.t;
        t.chat = chat("Research flights");
        t.chat.terminal = Some((End::Failed, "Failed".into()));
        assert!(!t.can_resume());
        t.chat.history.push(Item::User("Research flights".into()));
        for end in [End::Partial, End::Failed, End::Stopped] {
            t.chat.terminal = Some((end, end.label().into()));
            assert!(t.can_resume());
            t.phase = Phase::Thinking;
            assert!(!t.can_resume());
            t.phase = Phase::Idle;
        }
        t.parent = Some(42);
        assert!(!t.can_resume());
        t.parent = None;
        t.chat.terminal = Some((End::Completed, String::new()));
        assert!(!t.can_resume());
        t.chat.terminal = None;
        assert!(!t.can_resume());
        t.chat.rows.push(Row { id: 2, kind: RowKind::Resume, text: chats::CLOSED_ROW.into(), detail: String::new() });
        t.restore_outcome();
        assert!(t.can_resume());
    }

    #[test]
    fn cancellation_distinguishes_awaiting_dispatch_from_an_uncertain_effect() {
        let mut a = agent();
        a.t.phase = Phase::Acting;
        a.t.run = a.new_run();
        let run = a.t.run;
        let old_cancel = a.t.cancel.clone();
        let mut step = op(1, 47);
        step.call.name = "click".into();
        assert!(a.t.may_write(&step.call.name));
        assert!(!a.t.may_write("read_page"));
        assert!(matches!(step.interrupted("Cancelled."), crate::browser::tools::Outcome::Skipped(_)));
        step.effect_dispatched = true;
        a.t.op = Some(step);
        a.cancel_run();
        assert!(old_cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(a.by_run(run), None);
        let step = a.t.op.take().unwrap();
        assert_eq!(a.by_req(47), None, "a late confirmation cannot update the cancelled step");
        assert!(matches!(step.interrupted("Cancelled."), crate::browser::tools::Outcome::Unknown(_)));
    }

    #[test]
    fn worker_events_and_script_results_find_their_task() {
        let mut a = agent();
        let one = running(&mut a, "Label emails", Some(3));
        let two = running(&mut a, "Book a table", Some(4));
        let (r1, r2) = (a.task(one).unwrap().run, a.task(two).unwrap().run);
        assert_ne!(r1, r2, "run numbers are unique across tasks");
        assert_eq!((a.by_run(r1), a.by_run(r2)), (Some(one), Some(two)));
        assert_eq!(a.by_run(r2 + 100), None, "a stopped run's events find nothing");
        let req = a.next_request();
        a.task_mut(two).unwrap().op = Some(op(4, req));
        assert_eq!(a.by_req(req), Some(two));
        assert_eq!(a.by_req(0), None, "0 is no request");
        assert_eq!(a.by_req(req + 1), None);
        // Stopping one cancels only its own request.
        assert!(a.switch(one));
        a.cancel_run();
        assert_eq!(a.by_run(r1), None, "its old run is ignored from now on");
        assert_eq!(a.by_run(r2), Some(two), "the other carries on");
        assert!(a.task(one).unwrap().cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!a.task(two).unwrap().cancel.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn a_tab_held_by_one_busy_task_is_another_tasks_no() {
        let mut a = agent();
        let one = running(&mut a, "One", Some(7));
        let two = running(&mut a, "Two", None);
        a.task_mut(two).unwrap().tabs.insert(9);
        assert_eq!((a.holder(7), a.holder(9), a.holder(8)), (Some(one), Some(two), None));
        assert_eq!(a.held_tabs(), vec![7, 9]);
        // Two tasks wanting the same tab: the second is told it's taken (call_tab), until the
        // first is done with it.
        a.task_mut(one).unwrap().phase = Phase::Idle;
        assert_eq!(a.holder(7), None, "an idle task holds nothing");
        assert_eq!(a.held_tabs(), vec![9]);
    }

    #[test]
    fn background_tasks_are_refused_what_changes_the_screen() {
        for tool in ["activate_tab", "split_with", "separate_split", "switch_space", "toggle_sidebar", "set_sidebar_width", "toggle_fullscreen", "new_space", "reopen_closed_tab"] {
            assert_eq!(screen_refusal(tool), Some(NOT_ON_SCREEN), "{tool}");
        }
        for tool in ["open_tab", "read_page", "click", "navigate", "close_tab", "get_browser_state", "save_file"] {
            assert_eq!(screen_refusal(tool), None, "{tool}");
        }
    }

    #[test]
    fn a_background_task_works_only_in_its_own_tabs() {
        let mut a = agent();
        a.t.background = true;
        a.t.phase = Phase::Thinking;
        // No tab of its own yet: it opens one, never falls back to the user's.
        assert_eq!(a.tab_for_call(None, None, Some(1)), Err(NO_TAB_YET.into()));
        assert_eq!(a.tab_for_call(Some(1), None, Some(1)), Err(USERS_TAB.into()), "the active tab is the user's");
        a.t.tabs.insert(20);
        a.t.tab = Some(20);
        assert_eq!(a.tab_for_call(None, Some(20), Some(1)), Ok(20));
        a.t.tabs.insert(21);
        assert_eq!(a.tab_for_call(Some(21), Some(20), Some(1)), Ok(21), "any tab it opened");
        // A foreground task falls back to the active tab, but not to one another task holds.
        a.t.background = false;
        a.t.tab = None;
        a.t.tabs.clear();
        assert_eq!(a.tab_for_call(None, None, Some(1)), Ok(1));
        running(&mut a, "Other", Some(1));
        let refused = a.tab_for_call(None, None, Some(1)).unwrap_err();
        assert!(refused.contains("in use by another task"), "{refused}");
        assert_eq!(a.tab_for_call(None, None, None), Err("There's no tab to work in. Open one with open_tab.".into()));
    }

    #[test]
    fn moving_a_running_task_to_the_background_preserves_its_run_and_work_tab() {
        let mut a = agent();
        assert!(!a.t.move_to_background(), "idle tasks don't move");
        a.t.phase = Phase::Acting;
        a.t.run = a.new_run();
        a.t.tab = Some(8);
        a.t.tabs.insert(9);
        let req = a.next_request();
        a.t.op = Some(op(8, req));
        let (run, chat) = (a.t.run, a.t.chat.id);
        let cancel = a.t.cancel.clone();

        assert!(a.t.move_to_background());
        assert!(!a.t.move_to_background(), "a task only moves once");
        assert_eq!((a.t.run, a.t.chat.id, a.t.phase, a.t.tab), (run, chat, Phase::Acting, Some(8)));
        assert!(Arc::ptr_eq(&a.t.cancel, &cancel));
        assert_eq!(a.by_req(req), Some(a.t.id), "an in-flight browser action still completes in this task");
        assert_eq!(a.held_tabs(), vec![8, 9]);
        assert_eq!(a.tab_for_call(None, Some(8), Some(1)), Ok(8));
        assert_eq!(a.tab_for_call(Some(1), Some(8), Some(1)), Err(USERS_TAB.into()));

        a.t.tab = Some(9);
        assert_eq!(a.tab_for_call(Some(8), Some(9), Some(1)), Ok(8), "the task can return to its work tab");
        a.t.phase = Phase::Idle;
        assert!(a.held_tabs().is_empty(), "the user's tab is released when the task ends");
    }

    #[test]
    fn a_panel_target_does_not_fall_back_to_the_visible_tab_when_closed() {
        let mut a = agent();
        a.t.explicit_target = true;
        a.t.tab = Some(20);
        assert_eq!(a.tab_for_call(None, a.t.tab, Some(1)), Ok(20));
        a.forget_tab(20);
        assert_eq!(a.tab_for_call(None, a.t.tab, Some(1)), Err("The target tab is unavailable. Choose a tab to work in.".into()));
        assert_eq!(a.tab_for_call(Some(21), a.t.tab, Some(1)), Ok(21));
    }

    #[test]
    fn a_question_in_one_task_doesnt_hold_up_another() {
        let mut a = agent();
        let asking = running(&mut a, "Book a table", Some(3));
        let working = running(&mut a, "Label emails", Some(4));
        a.task_mut(asking).unwrap().phase = Phase::Asking;
        let run = a.task(working).unwrap().run;
        // The other's model turns still find it; its tab is still its own.
        assert_eq!(a.by_run(run), Some(working));
        assert_eq!(a.holder(4), Some(working));
        assert_eq!(a.running(), 2, "a task waiting on the user keeps its slot");
        // The dock and the toolbar show the question first; Esc on the other's tab is for that one.
        assert_eq!(a.dock_primary(Some(4), Instant::now(), Duration::from_secs(5)), (Some(asking), 1));
        assert_eq!(a.escape_target(false, Some(4)), Some(working));
        assert_eq!(a.escape_target(false, Some(3)), Some(asking), "Esc answers \"Not now\" in its tab");
        assert_eq!(a.task(asking).unwrap().state(), "needs");
    }

    #[test]
    fn a_fifth_task_waits_for_a_slot() {
        let mut a = agent();
        let ids: Vec<TaskId> = (0..MAX_RUNNING_TASKS).map(|i| running(&mut a, &format!("T{i}"), None)).collect();
        let fifth = running(&mut a, "Fifth", None);
        a.task_mut(fifth).unwrap().phase = Phase::Waiting;
        assert_eq!(a.running(), MAX_RUNNING_TASKS);
        assert_eq!(a.next_waiting(), None, "no slot while four act");
        assert_eq!(a.task(fifth).unwrap().state(), "waiting");
        assert!(a.task(fifth).unwrap().busy(), "it can be stopped like a running one");
        a.task_mut(ids[2]).unwrap().phase = Phase::Idle;
        assert_eq!(a.next_waiting(), Some(fifth));
    }

    #[test]
    fn esc_stops_the_task_the_user_is_looking_at() {
        let mut a = agent();
        let bg = running(&mut a, "Background", Some(5));
        let here = running(&mut a, "Here", Some(2));
        a.focus(bg);
        // The panel has focus: the task it shows.
        assert_eq!(a.escape_target(true, Some(2)), Some(bg));
        // The page has focus: the task working in the active tab, never another.
        assert_eq!(a.escape_target(false, Some(2)), Some(here));
        assert_eq!(a.escape_target(false, Some(9)), None, "nothing works in that tab");
        assert_eq!(a.escape_target(false, None), None);
        // A panel showing an idle task: Esc does nothing there.
        let idle = a.add_task(chat("Done one"));
        a.focus(idle);
        assert_eq!(a.escape_target(true, Some(2)), None);
    }

    #[test]
    fn switching_tasks_keeps_each_ones_grants_and_budget() {
        let mut a = agent();
        let one = a.t.id;
        a.grants.seen.insert("https://a.example/x".into());
        a.grants.user_hosts.insert("a.example".into());
        a.answer_site("https://shop.example", Answer::Task);
        a.answer_site("https://saved.example", Answer::Always);
        a.grants.uploads.insert("https://up.example".into());
        a.grants.mcp_chat.insert("linear".into());
        a.t.budget.spend("click", &Value::Null);
        a.t.watch.new_task("Label emails");
        let two = a.add_task(chat("Two"));
        assert!(a.switch(two));
        assert_eq!(a.t.id, two);
        assert!(a.grants.seen.is_empty() && a.grants.user_hosts.is_empty() && a.grants.task_sites.is_empty(), "one task's reading opens nothing for another");
        assert!(a.grants.uploads.is_empty() && a.grants.mcp_chat.is_empty());
        assert_eq!(a.t.budget.used, 0, "budgets and check-ins are per task");
        assert_eq!(a.t.watch.goal, "", "screening is per task");
        assert_eq!(a.grants.level("https://saved.example"), Some(Level::Act), "a site allowed once is allowed for all tasks");
        assert!(matches!(policy::check_page("https://shop.example", "Click", &Default::default(), &a.grants, false), policy::Decision::Ask(_)));
        a.grants.seen.insert("https://b.example/y".into());
        assert!(a.switch(one));
        assert_eq!(a.grants.seen.iter().collect::<Vec<_>>(), vec!["https://a.example/x"]);
        assert!(a.grants.task_sites.contains("https://shop.example"));
        assert_eq!(a.t.budget.used, 1);
        assert_eq!(a.t.watch.goal, "Label emails");
        assert!(a.switch(two));
        assert_eq!(a.grants.seen.iter().collect::<Vec<_>>(), vec!["https://b.example/y"]);
        assert!(!a.switch(999), "no such task");
    }

    #[test]
    fn a_sign_in_allowed_for_one_task_is_not_allowed_for_another() {
        use crate::agent::vault::{Need, Scope, What};
        let mut a = agent();
        let one = a.t.id;
        let now = 1_000;
        let id = a.vault.vault().add_login("https://mail.example", "me", "pw", "", now).unwrap();
        a.vault.vault().grant(&id, Scope::Task, now);
        a.vault.vault().filled(&id, What::SignIn, true, now);
        let two = a.add_task(chat("Two"));
        assert!(a.switch(two));
        assert_eq!(a.vault.vault().decide(&id, What::SignIn, now + 1), Need::Ask, "\"Allow for this task\" is that task's");
        assert_eq!(a.vault.vault().decide(&id, What::Code, now + 1), Need::Ask, "nor does its code follow without asking");
        assert!(a.switch(one));
        assert_eq!(a.vault.vault().decide(&id, What::SignIn, now + 1), Need::Run);
        assert_eq!(a.vault.vault().decide(&id, What::Code, now + 1), Need::Run);
        // The vault opened after a task got grants elsewhere: switching still works.
        assert!(a.switch(two));
        a.vault.vault().end_task();
        assert!(a.switch(one));
        assert_eq!(a.vault.vault().decide(&id, What::SignIn, now + 1), Need::Run, "another task ending leaves this one's");
    }

    #[test]
    fn the_dock_shows_who_needs_the_user_then_the_tab_on_screen_then_the_latest() {
        let mut a = agent();
        let linger = Duration::from_secs(8);
        let now = Instant::now();
        assert_eq!(a.dock_primary(Some(1), now, linger), (None, 0));
        let here = running(&mut a, "Here", Some(1));
        let later = running(&mut a, "Later", Some(2));
        assert_eq!(a.dock_primary(Some(1), now, linger), (Some(here), 1));
        assert_eq!(a.dock_primary(Some(9), now, linger), (Some(later), 1));
        // A question in one task while the other runs: the question comes first.
        a.task_mut(later).unwrap().phase = Phase::Asking;
        assert_eq!(a.dock_primary(Some(1), now, linger), (Some(later), 1));
        assert_eq!(a.task(later).unwrap().state(), "needs");
        assert_eq!(a.task(here).unwrap().state(), "run");
        // Paused while the user uses its tab also needs them.
        a.task_mut(later).unwrap().phase = Phase::Acting;
        a.task_mut(here).unwrap().steer.paused = Some(Pause { since: now, by: PauseBy::TakeOver, long: false });
        assert_eq!(a.task(here).unwrap().state(), "paused");
        assert_eq!(a.dock_primary(Some(2), now, linger), (Some(here), 1));
        // Done: shown for a while after, then gone.
        for id in [here, later] {
            let t = a.task_mut(id).unwrap();
            t.phase = Phase::Idle;
            t.steer = steer::Steer::default();
            t.ended = Some(now);
        }
        a.task_mut(here).unwrap().end = End::Stopped;
        assert_eq!(a.task(here).unwrap().state(), "stopped");
        assert_eq!(a.dock_primary(None, now, linger).1, 0);
        assert!(a.dock_primary(None, now, linger).0.is_some());
        assert_eq!(a.dock_primary(None, now + linger, linger), (None, 0));
    }

    #[test]
    fn a_closed_tab_leaves_every_task() {
        let mut a = agent();
        let one = running(&mut a, "One", Some(4));
        let two = running(&mut a, "Two", Some(5));
        a.task_mut(two).unwrap().tabs.extend([4, 6]);
        a.task_mut(one).unwrap().op = Some(op(4, 3));
        a.task_mut(one).unwrap().glow_tab = Some(4);
        assert_eq!(a.forget_tab(4), vec![one], "its call in progress fails");
        assert_eq!(a.task(one).unwrap().tab, None);
        assert_eq!(a.task(one).unwrap().glow_tab, None);
        assert_eq!(a.task(two).unwrap().tabs.iter().copied().collect::<Vec<_>>(), vec![6]);
        assert_eq!(a.task(two).unwrap().tab, Some(5), "the other keeps its own");
    }

    #[test]
    fn take_over_pauses_only_the_task_in_that_tab() {
        let mut a = agent();
        let one = running(&mut a, "One", Some(4));
        let two = running(&mut a, "Two", Some(5));
        assert_eq!(a.holder(4), Some(one));
        assert!(a.switch(one));
        assert!(a.t.input_pauses(4) && !a.t.input_pauses(5));
        a.pause(PauseBy::Input, Instant::now());
        assert!(a.holds_calls());
        assert!(a.switch(two));
        assert!(!a.holds_calls(), "the other task keeps going");
        assert!(a.t.input_pauses(5));
    }

    #[test]
    fn notifications_only_when_the_user_isnt_looking() {
        // Window in the background: always.
        assert!(should_notify(false, true, true));
        // Window focused, panel closed (or on another task), the task's tab not on screen.
        assert!(should_notify(true, false, false));
        // Its tab is on screen, or the panel shows it: they can see it.
        assert!(!should_notify(true, true, false));
        assert!(!should_notify(true, false, true));
    }

    #[test]
    fn finished_tasks_are_pruned_oldest_first_and_empty_ones_go() {
        let mut a = agent();
        let empty = a.add_task(Chat::new(chats::new_id(), Provider::Anthropic, "m".into()));
        let ids: Vec<TaskId> = (0..MAX_DONE_TASKS + 2).map(|i| a.add_task(chat(&format!("T{i}")))).collect();
        let busy = running(&mut a, "Busy", None);
        a.prune_tasks();
        assert!(a.task(empty).is_none());
        assert!(a.task(ids[0]).is_none() && a.task(ids[1]).is_none());
        assert!(a.task(ids[2]).is_some() && a.task(busy).is_some());
        assert!(a.task(a.focused).is_some());
    }

    /// A running worker of `parent` (09).
    pub(in crate::browser) fn running_task(a: &mut AgentUi, title: &str) -> TaskId {
        running(a, title, None)
    }

    pub(in crate::browser) fn worker(a: &mut AgentUi, parent: TaskId, title: &str, tab: Option<TabId>) -> TaskId {
        let id = running(a, title, tab);
        let t = a.task_mut(id).unwrap();
        t.parent = Some(parent);
        t.background = true;
        id
    }

    /// An app's own session task (21): background, nobody there, its tool calls its own.
    fn app_task(a: &mut AgentUi) -> TaskId {
        let id = running(a, "Claude Code", None);
        let t = a.task_mut(id).unwrap();
        t.background = true;
        t.unattended = true;
        t.origin = Origin::App { name: "Claude Code".into(), conn: 3, direct: true };
        id
    }

    #[test]
    fn a_fan_out_takes_one_running_slot_however_many_workers_it_has() {
        let mut a = agent();
        let parent = running(&mut a, "Check 20 postings", Some(1));
        for i in 0..6 {
            worker(&mut a, parent, &format!("Posting {i}"), Some(20 + i));
        }
        assert_eq!(a.running(), 1, "the workers don't count");
        for i in 0..MAX_RUNNING_TASKS - 2 {
            running(&mut a, &format!("T{i}"), None);
        }
        let waiting = running(&mut a, "Waits?", None);
        a.task_mut(waiting).unwrap().phase = Phase::Waiting;
        assert_eq!(a.next_waiting(), Some(waiting), "a slot is still free for the user's own task");
        a.task_mut(waiting).unwrap().phase = Phase::Thinking;
        assert_eq!(a.running(), MAX_RUNNING_TASKS);
        // Their tabs are held (kept awake, parked) like any task's.
        assert!(a.held_tabs().contains(&20) && a.held_tabs().contains(&25));
    }

    #[test]
    fn the_dock_shows_a_workers_question_as_its_parents() {
        let mut a = agent();
        let other = running(&mut a, "Book a table", Some(2));
        let parent = running(&mut a, "Check postings", Some(1));
        let w1 = worker(&mut a, parent, "Posting 1", Some(20));
        worker(&mut a, parent, "Posting 2", Some(21));
        let now = Instant::now();
        let linger = Duration::from_secs(8);
        assert_eq!(a.dock_primary(None, now, linger), (Some(parent), 1), "the latest user task; workers aren't counted as others");
        a.task_mut(w1).unwrap().phase = Phase::Asking;
        assert_eq!(a.dock_primary(Some(2), now, linger), (Some(parent), 1), "a worker's question is its parent's");
        // The user looking at a worker's tab: the dock is about its parent.
        a.task_mut(w1).unwrap().phase = Phase::Acting;
        assert_eq!(a.dock_primary(Some(20), now, linger).0, Some(parent));
        assert_eq!(a.dock_primary(Some(2), now, linger).0, Some(other));
        // A worker that ended isn't the dock's "done" either.
        for t in a.tasks_iter_mut() {
            t.phase = Phase::Idle;
            t.ended = Some(now);
        }
        assert_ne!(a.dock_primary(None, now, linger).0, Some(w1));
    }

    #[test]
    fn workers_dont_crowd_out_finished_tasks_and_go_with_their_parent() {
        let mut a = agent();
        let parent = a.add_task(chat("Check postings"));
        let workers: Vec<TaskId> = (0..MAX_DONE_TASKS + 5).map(|i| {
            let w = a.add_task(chat(&format!("Posting {i}")));
            a.task_mut(w).unwrap().parent = Some(parent);
            w
        }).collect();
        let older: Vec<TaskId> = (0..3).map(|i| a.add_task(chat(&format!("Older {i}")))).collect();
        a.prune_tasks();
        assert!(a.task(parent).is_some() && older.iter().all(|&o| a.task(o).is_some()), "finished tasks aren't pushed out by workers");
        assert!(workers.iter().all(|&w| a.task(w).is_some()), "kept while their parent is listed");
        a.remove_task(parent);
        a.prune_tasks();
        assert!(workers.iter().all(|&w| a.task(w).is_none()), "they go with it");
        // A busy worker stays whatever happens.
        let busy = running(&mut a, "Busy worker", None);
        a.task_mut(busy).unwrap().parent = Some(999);
        a.prune_tasks();
        assert!(a.task(busy).is_some());
    }

    #[test]
    fn a_worker_starts_with_its_parents_reading_and_a_task_grant_reaches_them_all() {
        let mut a = agent();
        let parent = a.t.id;
        a.grants.seen.insert("https://jobs.example/1".into());
        a.grants.user_hosts.insert("jobs.example".into());
        a.grants.task_sites.insert("https://apply.example".into());
        let w1 = a.add_task(chat("Posting 1"));
        let w2 = a.add_task(chat("Posting 2"));
        a.inherit_grants(w1);
        a.inherit_grants(w2);
        assert!(a.switch(w1));
        assert!(a.grants.seen.contains("https://jobs.example/1") && a.grants.user_hosts.contains("jobs.example"));
        assert!(a.grants.task_sites.contains("https://apply.example"));
        // "Only this task" on one worker's question: the parent and every worker have it.
        a.share_task_site(&[parent, w1, w2], "https://greenhouse.example");
        assert!(a.grants.task_sites.contains("https://greenhouse.example"), "the current one");
        assert!(a.switch(w2));
        assert!(a.grants.task_sites.contains("https://greenhouse.example"));
        assert!(a.switch(parent));
        assert!(a.grants.task_sites.contains("https://greenhouse.example"));
        assert!(!a.grants.seen.is_empty(), "the parent keeps its own");
    }

    #[test]
    fn an_apps_task_works_only_in_tabs_it_opened_or_was_given() {
        let mut a = agent();
        let id = app_task(&mut a);
        let user = running(&mut a, "The user's own", Some(4));
        assert!(a.switch(id));
        assert_eq!(a.t.origin.direct_app(), Some((3, "Claude Code")));
        assert_eq!(a.t.origin.app(), Some("Claude Code"));
        // Like any background task: nothing on screen, no user tab without sharing.
        assert_eq!(screen_refusal("activate_tab"), Some(NOT_ON_SCREEN));
        assert_eq!(a.tab_for_call(None, None, Some(1)), Err(NO_TAB_YET.into()));
        assert_eq!(a.tab_for_call(Some(1), None, Some(1)), Err(USERS_TAB.into()), "the user's tab, until they share it");
        let refused = a.tab_for_call(Some(4), None, Some(1)).unwrap_err();
        assert!(refused.contains("in use by another task"), "never another task's tab: {refused}");
        a.t.tabs.insert(30);
        assert_eq!(a.tab_for_call(Some(30), None, Some(1)), Ok(30), "a tab it opened");
        // A tab the user shared joins its tabs.
        a.t.tabs.insert(1);
        assert_eq!(a.tab_for_call(Some(1), None, Some(1)), Ok(1));
        assert!(a.switch(user));
        assert!(a.tab_for_call(Some(30), None, Some(4)).unwrap_err().contains("in use by another task"), "and no other task acts in its tabs");
    }

    #[test]
    fn an_apps_calls_meet_the_same_rules_as_the_agents() {
        let mut a = agent();
        a.grants.set_rule("blocked.example", Some(Level::Blocked));
        a.grants.set_rule("readonly.example", Some(Level::Read));
        a.grants.set_rule("trusted.example", Some(Level::Act));
        let page = |a: &AgentUi, origin: &str| policy::check_page(origin, "Click", &Default::default(), &a.grants, false);
        let read = |a: &AgentUi, origin: &str| policy::check_read(origin, &a.grants);
        let mine = [
            read(&a, "https://blocked.example"),
            page(&a, "https://readonly.example"),
            page(&a, "https://new.example"),
            page(&a, "https://trusted.example"),
        ];
        let id = app_task(&mut a);
        assert!(a.switch(id));
        let apps = [
            read(&a, "https://blocked.example"),
            page(&a, "https://readonly.example"),
            page(&a, "https://new.example"),
            page(&a, "https://trusted.example"),
        ];
        assert_eq!(mine, apps, "the same decisions");
        assert!(matches!(apps[0], policy::Decision::Deny(_)), "No access is no access");
        assert!(matches!(apps[2], policy::Decision::Ask(_)), "a new site asks");
        // "Only this task" for the agent doesn't carry over to the app's task.
        let mut b = agent();
        b.answer_site("https://shop.example", Answer::Task);
        let app = app_task(&mut b);
        assert!(b.switch(app));
        assert!(matches!(policy::check_page("https://shop.example", "Click", &Default::default(), &b.grants, false), policy::Decision::Ask(_)));
    }

    #[test]
    fn the_task_list_names_the_app() {
        let mut a = agent();
        let id = app_task(&mut a);
        assert_eq!(a.task(id).unwrap().origin.name(), "app");
        let run_task = Origin::App { name: "Codex".into(), conn: 4, direct: false };
        assert_eq!((run_task.app(), run_task.direct_app()), (Some("Codex"), None), "a whole task handed over isn't a direct session");
        assert_eq!((Origin::User.app(), Origin::User.direct_app()), (None, None));
    }

    #[test]
    fn a_task_with_history_isnt_empty() {
        let mut t = Task::new(1, Chat::new(1, Provider::Anthropic, "m".into()));
        assert!(t.is_empty());
        t.chat.history.push(Item::User("hi".into()));
        t.chat.rows.push(Row { id: 1, kind: RowKind::User, text: "hi".into(), detail: String::new() });
        assert!(!t.is_empty());
        assert_eq!(Origin::User.name(), "user");
    }
}
