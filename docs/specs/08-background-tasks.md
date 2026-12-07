# 08. Background tasks

Status: Built (see "As built" at the end) · Phase 2 · Size L · Depends on: 06, 07

## Problem

The agent does one thing at a time, in front of the user:

- `AgentUi` (`src/browser/agent_run.rs`) holds exactly one conversation and one run: one
  `chat`, `run`, `cancel`, `phase`, `tab`, `queue`, `op`, `ask`, `steps`, `pending`. A second
  request while it works is appended to the same task (`agent_start`: "Goes with the next
  request").
- It works in the tab the user is on (`agent_start` picks `tab.or(self.active)`), and
  `open_tab` brings new tabs to the front unless the model passes `background: true`.
- The sidebar shows one agent marker (`agent_tab_marker` matches `self.agent.tab` only).
- Only that one tab is kept awake: `suspend_idle_tabs` (`src/browser.rs`) skips
  `agent_busy_tab()`. Any other tab the agent touches can be frozen by `TrySuspend` after five
  minutes, and every hidden tab is `SetIsVisible(false)` with a low memory target, so its page
  stops rendering.
- The user isn't told when a task ends or needs them unless the panel or dock is on screen.

So "label my emails" blocks the browser window for as long as it runs, and two errands can't
run side by side.

## What others do

- **Aside** (docs): "Tasks run in parallel in background tabs without taking over your browser
  window." Agent tabs go into an "Agent Tabs" group, start muted, and close after 15 idle
  minutes (configurable). Aside patched Chromium so background agent tabs open without taking
  focus, and renders them at a fixed 1440×900 (company blog). Agent Activity shows every task
  working in a tab with a live preview; tasks get their own sidebar in 2.0. Notifications for
  "needs attention", task done and routine done.
- **Comet** (official changelog, Oct 2025): Background Assistants (Max plan) "run many agentic
  tasks at once… from a Background Assistants page", which also handles "confirmations and
  follow-ups in one place". TechCrunch describes it as a "mission control" with each task's
  progress, the option to step in, and a notification when a task finishes. No concurrency
  limit is published. Reviewers (DataCamp, 2025) saw a single task work in a background tab
  and bring it forward only for the final booking step.

## Goal

- Several tasks at once, each with its own conversation, tabs, questions and Stop.
- A task can run in the background: its own tabs, never changing what's on screen.
- Agent tabs keep rendering while hidden, so reading, clicking and screenshots work.
- One place to see every task, and a notification when one finishes or needs the user.

## Non-goals

- Tasks that survive a restart (06 keeps conversations; resuming a half-done run is later).
- Tasks running in the cloud or with the window closed (19 covers schedules).
- Splitting one task into parallel workers (09).

## What the user sees

**Starting.** The composer's Send menu (07) gains **Run in background** (Alt+Enter). The
command bar's "Ask the agent: …" item gets a second action, "Run in the background". A task
started from a tab's menu ("Ask the agent") stays in the foreground, in that tab.

A background task shows in the panel's task list and the dock says "Started in the background ·
Show". The user's tab, space and split don't change.

**Agent tabs.** Tabs a background task opens appear in the sidebar of the current space under
a collapsible group header:

> ▾ **Agent** · 2 working

Each row has the usual agent marker ("Agent · Opening mail.google.com"). The tabs are muted.
Clicking one shows it like any tab; the task keeps running (if the user clicks into the page,
07 pauses it). Right-click: **Keep this tab** (moves it to today's tabs), **Stop task**, Close.
When the task ends, its tabs stay for 15 minutes, then close quietly. The group disappears
when empty.

**The task list.** The panel header's title becomes a switcher (`Tasks ▾`). The list:

| | |
|---|---|
| ● **Label recent emails** | Working · Labelling 12 emails · mail.google.com |
| ! **Book a table for Friday** | Needs your OK |
| ✓ **Compare these three laptops** | Done · 2 min ago |

Picking one shows its conversation; the composer then talks to that task. **New task** at the
top starts a fresh one. Each running row has a Stop button; the list's footer has **Stop all**
when two or more run.

**The dock** shows the most urgent task: one that needs the user first ("Needs your OK: Book a
table for Friday"), otherwise the task working in the tab on screen, otherwise the latest
running one, plus a pill "+2 running" that opens the panel on the task list.

**Notifications.** When the window isn't focused, or the task's tab isn't on screen:

- "**Label recent emails** is done. Labelled 46 emails under 5 labels." (click: open the panel
  on that task)
- "**Book a table for Friday** needs your OK: Click “Reserve”." (click: open it with the
  question)

The toolbar's Agent button shows `attn` when any task needs the user.

**Esc** stops, or answers "Not now" for, the task the user is looking at: the task open in the
panel when the panel has focus, otherwise the task working in the active tab. It never stops
other tasks. With no such task, Esc does nothing.

## Design

### The Task type

`AgentUi` keeps what is shared (panel and dock views, settings, credentials, site grants,
models list, sign-in, `script_id`, row and request counters). Everything per-run moves into a
`Task`:

```rust
pub(super) type TaskId = u64;

pub(super) struct Task {
    pub id: TaskId,
    pub chat: Chat,
    /// Unique across all tasks (AgentUi::next_run), so a worker event finds its task.
    pub run: u64,
    pub cancel: Arc<AtomicBool>,
    pub phase: Phase,
    pub paused: Option<Pause>,          // 07
    pub background: bool,
    /// The tab it works in.
    pub tab: Option<TabId>,
    /// Tabs it opened; in the space's Agent group while it runs and for 15 minutes after.
    pub tabs: BTreeSet<TabId>,
    pub queue: VecDeque<ToolCall>,
    pub op: Option<Op>,
    pub ask: Option<Ask>,
    pub steps: u32,
    pub started: Option<Instant>,
    pub ended: Option<Instant>,
    pub checkpoint: usize,
    pub last_run: Option<(u32, u64)>,
    pub pending: Vec<String>,
    pub live: LiveText,                 // live_text, live_note, live_tool
    pub undo: HashMap<u64, Undo>,
    pub done_text: HashMap<u64, String>,
    /// Links seen and hosts named in this task (today's Grants::seen / user_hosts).
    pub seen: HashSet<String>,
    pub user_hosts: HashSet<String>,
    pub parent: Option<TaskId>,         // 09
}

pub(super) struct AgentUi {
    // …shared fields…
    pub tasks: Vec<Task>,
    /// The task the panel shows and the composer talks to.
    pub focused: TaskId,
    next_task: u64,
    next_run: u64,
}
```

`Grants` splits: `sites` stays shared (in `AgentUi`), `seen` and `user_hosts` move to `Task`.
`policy::check_navigate` and `check_page` take a `&Grants` built per call from both
(`Grants { sites: &shared, seen: &task.seen, user_hosts: &task.user_hosts }` with borrowed
fields), so policy code doesn't change shape.

Past chats (`past`, today up to 20) become finished tasks in `tasks`; 06 persists them.

### Finding the task

- **Worker events** carry `run` (`WorkerEvent::Live { run, .. }`, `Turn { run, .. }`).
  `on_worker` finds `tasks.iter_mut().find(|t| t.run == run)`; nothing found means the run was
  stopped, as today.
- **Script and DevTools results** carry `req` (`on_script(req, ..)`); it finds the task whose
  `op.req == req`. `next_request()` stays global, so `req`s never clash.
- **Tab events** (`on_tab_loaded_for_agent`, `agent_tab_gone`) check every task's `op.tab`,
  `tab` and `tabs`.

Every function that touches the run takes `TaskId`: `send_request(tid)`, `next_call(tid)`,
`start_call(tid, ..)`, `finish_call(tid, ..)`, `agent_ask(tid, ..)`, `approve(tid, ..)`,
`stop_task(tid, note)`, `finish_run(tid)`, `op_result(tid, ..)`. The `kick` flag becomes a
`BTreeSet<TaskId>` drained in `flush_agent`. The single `TIMER_AGENT` stays and ticks all busy
tasks.

### One tab, one task

A task may act on a tab only if no other busy task holds it. `call_tab` (`tools.rs`) gains:

```rust
if let Some(other) = self.task_holding(id).filter(|&o| o != tid) {
    return Err(format!("Tab {id} is in use by another task. Open your own tab with open_tab."));
}
```

A task holds its `tab` and its `tabs` while busy. The user's own tabs can be held by a
foreground task only.

### Background rules

A background task never changes what's on screen. In `start_call`, before policy:

- `activate_tab`, `split_with`, `separate_split`, `switch_space`, `toggle_sidebar`,
  `set_sidebar_width`, `toggle_fullscreen` fail with "This task runs in the background and
  can't change what's on screen. Pass tab_id to work in a tab without showing it."
- `open_tab` always opens in the background, in the Agent group of the space that was current
  when the task started, and the new tab becomes the task's `tab`.
- `close_tab`, `navigate`, `back`, `forward`, `move_tab_to_space` on a tab the task doesn't
  hold fail with "That's the user's tab; open your own with open_tab."
- With no `tab` yet, page tools fail with "Open a tab with open_tab first." The task's first
  message carries the user's current tab as context (`agent_start`'s `page_block`), so the model
  can `open_tab` its URL.

### The Agent group in the sidebar

`Tab` (`src/browser.rs`) gains `owner: Option<TaskId>` and `agent_until: Option<Instant>`.
The sidebar state per space adds an `agent` list next to `pinned` and `today`:

```json
{ "agent": { "tabs": [ { "id": 41, "title": "Inbox (12)", "agent": { "state": "run", "step": "Labelling 12 emails" } } ], "working": 2 } }
```

`ui/chrome.js` renders it below today's tabs with the header "Agent · N working" (collapsible,
remembered per space in `localStorage`). Agent tabs:

- are muted on creation (`View::toggle_mute`; macOS can't mute, see below);
- are skipped by the archive (`clear_today`, the 12-hour archive) and by `suspend_idle_tabs`
  while their task is busy;
- aren't saved in `session.json` while owned (a task doesn't survive a restart);
- close 15 minutes after the task ends (`agent_until`, checked on the existing
  `SUSPEND_CHECK_MS` timer), unless the user chose Keep, which clears `owner`.

### Keeping hidden agent tabs working

Today a hidden tab is `SetIsVisible(false)` (its host window `SW_HIDE`) with
`MemoryUsageTargetLevel` low, and after five idle minutes `TrySuspend`. A hidden WebView2
page reports `document.visibilityState === "hidden"`, stops painting and requestAnimationFrame,
and Chromium throttles its timers (after five minutes hidden, chained timers wake at most once
a minute). Pages that render lists lazily, wait on animation frames or poll with timers then
stall, and `Page.captureScreenshot` returns a stale or blank picture.

Plan: an agent tab that isn't on screen is **parked, not hidden**: kept
`SetIsVisible(true)`, laid out at a fixed size, and placed outside the card's visible area in
the same parent window, the same technique the panel already uses ("parked just outside the
card while closed so it keeps its picture", `place_agent`). The parent window is visible, so
Chromium treats the page as visible and renders it.

- Size: the card's current size (so pages lay out as the user would see them), not smaller
  than 1280×800 DIP.
- `set_memory_target(true)` (normal) while parked and busy.
- Excluded from `TrySuspend` while busy (extend the `visible` set in `suspend_idle_tabs` with
  every busy task's `tab` and `tabs`).
- When the task ends, the tab goes back to normal hidden handling.

Limits to confirm on a real machine:

- **Minimized window.** Chromium's native window occlusion tracking marks pages in a minimized
  or fully covered window as hidden. Agent tabs then throttle like any other. Mitigation: warn
  in the dock ("Tasks may slow down while the window is minimized") rather than switching
  the whole browser's throttling off. Command-line switches such as
  `--disable-features=CalculateNativeWinOcclusion` or `--disable-background-timer-throttling`
  apply to the whole WebView2 environment, so to every tab's battery life; and all webviews
  sharing a user data folder must use the same environment options, so they can't be set for
  agent tabs alone.
- **Parked pages stealing focus.** A parked page that calls `focus()` must not take keyboard
  focus from the user's tab. The WebView2 controller only takes focus through
  `MoveFocus`; verify a parked page's `window.focus()` and `alert()` don't (dialogs are
  already handled per tab).

### Notifications

A small platform call, `host.notify(title, body, task)`:

- **Windows:** a toast through WinRT `ToastNotificationManager::CreateToastNotifierWithId`
  (feature `UI_Notifications` of the `windows` crate). An unpackaged app needs an
  AppUserModelID: set it on the process with `SetCurrentProcessExplicitAppUserModelID` and
  register it under `HKCU\Software\Classes\AppUserModelId\<id>` (`DisplayName`, `IconUri`).
  Clicking a toast activates the app with arguments; the arguments carry the task id.
  Fallback if a toast can't be shown: `FlashWindowEx` on the taskbar button.
- **macOS:** `UNUserNotificationCenter` needs a bundled app with a bundle identifier, which a
  `cargo run` build isn't. Bundled builds use it; otherwise `NSApp requestUserAttention`
  (the Dock icon bounces).

They fire only when the window isn't focused, or the task's tab isn't on screen and the panel
isn't showing that task. One per task per event; a "needs you" notification isn't repeated
while the same question waits.

### Limits

- `MAX_RUNNING_TASKS = 4` tasks acting at once. A fifth starts as "Waiting to start" and runs
  when one ends (the user can stop others).
- `MAX_AGENT_TABS = 12` tabs owned across all tasks; `open_tab` beyond it fails with "Too many
  agent tabs are open. Close one you're done with (close_tab) first."
- Model requests from different tasks run in parallel on worker threads. A 429 from one
  provider backs that task off (06's retry), not the others.
- On the ChatGPT plan the usage limit is shared: `UsageLimit` from any task pauses every task
  on that provider with the same "Plan limit reached" row.

### Panel and dock

- `agent_state` sends the focused task in full (as today's `chat`) plus a summary list:
  `"tasks": [{ "id", "title", "state": "run|needs|paused|done|stopped|failed|waiting", "step", "tab": {title,favicon}, "ended" }]`.
- New messages: `"focusTask" {id}`, `"newTask"`, `"stopTask" {id}`, `"stopAll"`,
  `"send" {text, background}`.
- The dock state carries `primary` (the task it shows) and `others` (count running).

### macOS

The same task model. Differences: agent tabs can't be muted (WebKit gives no mute; say so in
the group's tooltip); parking off-screen should keep WKWebView rendering inside a visible
window, to be confirmed on a Mac; notifications as above.

## As built

**The task type** (`src/browser/agent_run/tasks.rs`). Every function that touches a run doesn't
take a `TaskId` (the design above). Instead, `AgentUi.t` is the *current* task, and
`AgentUi.tasks` holds the others. Between events the current task is the focused one, the task
the panel shows. Anything for another task runs inside `Browser::with_task(id, |b| …)`, which
swaps that task in, runs, and swaps it back. So the existing loop (`send_request`, `next_call`,
`start_call`, `finish_call`, `agent_ask`, `finish_run`, `stop_agent`, …) is unchanged and
reads `self.agent.t`. This is the API 09, 16, 19 and 21 build on:

- `Task { id, chat, run, cancel, phase, background, origin: Origin, parent: Option<TaskId>,
  unattended, space, tab, tabs, queue, op, ask, budget, … , grants: TaskGrants, told }`.
  `Origin::User` is the only origin so far; 19 and 21 add theirs. `parent` (09) and
  `unattended` (19, 21) are carried and listed, but nothing sets them yet.
- `Browser::start_task(Start { text, tab, context, history, background, origin, parent,
  unattended, .. }) -> Option<TaskId>` starts a task of its own. The task waits ("Waiting to
  start") when `MAX_RUNNING_TASKS` already act. `stop_task(id, note)`, `stop_all()`,
  `new_task()`, `with_task(id, f)`, `tasks_json()`, `notify_task(Told)`.
- `AgentUi`: `add_task`, `switch(id)` (makes a task current, swapping its grants in),
  `focus(id)` / `focus_task(id)`, `new_run()` (run numbers unique across tasks),
  `cancel_run()`, `by_run`, `by_req`, `by_chat`, `holder(tab)`, `working_in(tab)`,
  `held_tabs()`, `tab_for_call(asked, own, active)`, `escape_target(panel_focused, active)`,
  `dock_primary(active, now, linger)`, `forget_tab(tab)`, `prune_tasks()`.
- **Grants.** `TaskGrants { task_sites, seen, user_hosts, mcp_chat, uploads }` belong to the
  task. Site rules and switches stay shared. They're swapped in with the task (`switch`), so the
  current task's grants sit in `AgentUi.grants` where `policy` reads them. `policy` doesn't
  change. This differs from the design above, which builds a borrowed `Grants` per call.
- **Routing.** Worker `Live` and `Turn` route by run, memory extraction by chat, script and
  DevTools results by `op.req`, MCP `Called` by run, and downloads by the chat that owns the file
  or the task working in that tab. Tab events go to every task. `kick` is a `BTreeSet<TaskId>`
  drained in `flush_agent`, which also starts waiting tasks and parks agent tabs. The one
  `TIMER_AGENT` ticks every busy task.
- **Chats are tasks.** `past` is gone: this run's conversations are tasks (up to 20 finished
  ones kept besides running ones, `prune_tasks`), and `history` lists saved chats that aren't
  among them. New chat / New task leaves a running task in the list. Opening a saved chat makes
  it a task. A running task's chat can't be deleted, nor can all chats while any task runs. At
  start, the latest chat opens in the panel, and every other chat the browser closed on comes
  back as a stopped task with Continue (`restore_chats`).

**Background rules** (`tools.rs`):

- A background task is refused, besides the actions in the design: `new_space`,
  `delete_space`, `reopen_closed_tab` and `clear_today` (`screen_refusal`), since they change
  what's on screen or the user's tabs.
- It acts only in tabs it holds: its `tab`, or the agent tabs it opened (`tab_for_call`). With
  no tab yet: "Open a tab with open_tab first." Any other tab: "That's the user's tab; open your
  own with open_tab."
- A foreground task may use the user's tabs, but never a tab another busy task holds: "Tab N
  is in use by another task. Open your own tab with open_tab."
- A task started from the panel, a page or the new tab page works in that tab when no other
  task holds it.
- `open_tab` and `restore_archived` in a background task open an agent tab in the task's space,
  muted and never on screen, up to `MAX_AGENT_TABS` across tasks. Tabs a foreground task opens
  are the user's today tabs; the task holds them while it runs.
- `get_browser_state` lists agent tabs (`agent_tab`) and tabs another task is using
  (`in_use_by_another_task`).

**Agent tabs** (`src/browser.rs`):

- `Tab` gains `owner`, `agent_until` and `parked`. The decisions are pure functions over the tab
  list, tested without a window: `idle_tabs` (archive), `suspendable`, `expired_agent_tabs`,
  `park_changes`, `saved_tabs`.
- Agent tabs are left out of `space_order`. So closing a tab never jumps to one, Ctrl+Tab and
  Ctrl+1–9 skip them, and Clear doesn't archive them.
- Dragging an agent tab into the user's list, or **Keep this tab**, makes it the user's tab.
- The sidebar state carries `agent: { tabs, working, canMute }`, with each agent tab's `task`
  for the menu's **Stop task**.
- A tab is parked whenever a busy task holds it and it's off screen, the user's tabs included:
  left shown, just right of its card, at least 1280×800 DIP, memory target normal. `retire`
  moves a held tab there instead of hiding it.
- Nothing is parked while the window is minimized. The "Tasks may slow down while the window is
  minimized" warning isn't built.
- Only compiled and unit-tested, not watched on a screen, since no browser windows were opened
  here:
  - whether a parked page keeps rendering
  - whether WKWebView keeps rendering off its card
  - focus stealing by parked pages
  - The manual checks under Testing are still to do.

**Esc** goes to the task the panel shows only while the panel has keyboard focus. The panel
reports that (`panelFocus {on}`), since the host's Esc accelerator also fires there. Otherwise
Esc goes to the task working in the active tab. `AGENT_BUSY` (whether the host takes Esc at
all) is "there's such a task".

**Notifications.**

- `host.notify(title, body, task) -> bool`. It returns true when a click on the notification
  will come back, as `WorkerEvent::NotificationClicked(task)`.
- **Windows:** a WinRT toast under the AppUserModelID `Browser.Agent`, registered in
  HKCU\Software\Classes\AppUserModelId with the display name "Browser" (no icon yet).
  - The id is *not* set on the process: `SetCurrentProcessExplicitAppUserModelID` would change
    how the taskbar groups and pins the window.
  - Clicks arrive through the toast's `Activated` event while the browser runs.
  - If a toast can't be shown, the taskbar button flashes (`FlashWindowEx`).
- **macOS:** User Notifications in a bundled app, with a delegate that shows banners in front
  too and reports clicks. A bare build bounces the Dock icon instead.
- Without a click to come back (a flash or a bounce), focusing the window shows that task.
- They fire when the window isn't the foreground window, or when the task's tab isn't on screen
  and the panel isn't showing the task. Each event notifies once per task; a new question
  notifies again.
- Titles: "*Task* is done" / "*Task* stopped" / "*Task* needs you", with the outcome or the
  question as the body.

**Limits as built:**

- `MAX_RUNNING_TASKS = 4`, `MAX_AGENT_TABS = 12`, `AGENT_TAB_LINGER = 15 min`.
- A plan usage limit (`UsageLimit`) *ends* every busy task on that provider with the same error
  row; it doesn't pause them. Continue or a new message restarts one once the limit resets.
  There's no paused-for-limit state to resume from.

**UI:**

- **Panel.** The title is the task switcher. Its menu has:
  - New task, which works while a task runs
  - the tasks, each with its state line and Stop when running
  - Stop all when two or more run
  - Earlier chats
  The switcher gets a dot when another task needs the user. Send's menu has **Run in
  background** (Alt+Enter, ⌥↵ on a Mac).
- **Dock.** It shows the most urgent task. A "+N running" pill opens the panel on the task list
  (`openTasks`), and "Started in the background · Show" shows for 4 seconds after a background
  start.
- **Command bar.** The "Ask the agent: …" row has a **Run in the background** button, and
  Alt+Enter does the same.
- **Sidebar.** The group header reads "Agent · N working". Folding is remembered per space in
  `localStorage`.

**Tests:**

- Rust unit tests:
  - `agent_run/tasks.rs`: routing, holding, the background rules and `tab_for_call`, the fifth
    task waiting, Esc, grants and budget per task, the dock's choice, a closed tab, take over in
    one task, a question in one task while another runs, when to notify, pruning
  - `browser.rs`: archive, suspend, expiry, parking, session
  - `agent_run.rs`: every interrupted task comes back with Continue
  - `win/notify.rs`: toast text is escaped
- Headless `tests/ui.mjs` (Chromium and WebKit): the task list, Stop, Stop all and New task, Run
  in background, the dock pill and "Started in the background", the Agent group (count,
  folding per space, menu, Keep), the command bar's second action.
- No live test was added: requests to providers didn't change. Each task's request is built and
  sent exactly as before, on its own worker thread.

## Safety

- Every task passes the same policy. Site grants are shared (a site allowed once is allowed for
  all tasks); "seen links" and "named hosts" stay per task, so one task's reading can't open
  addresses for another.
- A background task can't change what the user sees, and can't touch the user's tabs except
  the tab it was started from, when it was started from a tab (foreground).
- Questions from background tasks never auto-answer and never time out into "yes".
- Stop all is always one click away while anything runs.

## Testing

- Unit (`agent_run.rs`): worker events route by run; script results route by req; a tab held
  by one task is refused to another; background tasks are refused the on-screen actions;
  `MAX_RUNNING_TASKS` queues the fifth; Esc picks the right task (panel-focused vs active tab).
- Unit (`browser.rs`): agent tabs skip archive and suspension while busy, close 15 minutes after
  the task ends, Keep clears ownership, and aren't written to `session.json`.
- Headless (`tests/ui.mjs`): the Agent group renders, collapses and shows its count; the task
  list, Stop all, and the dock's "+N running" pill.
- Manual, recorded in the PR (no automated window tests): a parked tab keeps rendering
  (`requestAnimationFrame` count in a test page), screenshots aren't blank, the user's typing
  isn't interrupted while three tasks run.
- Live (`src/agent/live.rs`): two conversations streaming at once through the worker, each
  getting its own turn.

## Open questions

- Should a foreground task be movable to the background mid-run ("Keep working in the
  background")? Likely yes; it needs the task to stop holding the user's tab.
- Four running tasks and twelve tabs are guesses; measure memory with real sites.
- Per-task model choice (a cheap model for background errands) or one model for all?
- How should the Agent group behave when the user switches spaces: follow the task's
  starting space (this draft) or show in every space?
