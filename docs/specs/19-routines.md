# 19. Routines: scheduled and triggered tasks

Status: Built (see As built) · Phase 4 · Size L · Depends on: 08, 18

## Problem

The agent only works when the user is typing to it. "Every weekday at 9, list unread email
that needs a reply", "tell me when this page's price drops below 300", "every Monday, archive
last week's tabs in Work" all need the user to remember and ask again. Nothing in the browser
runs on a timer for the agent: `TIMER_AGENT` in `src/browser.rs` only ticks while a task is
running, and there is one task at a time (`AgentUi` holds a single `chat`, `queue` and `op`).

## What others do

- **Aside** (its own docs): Routines run on interval, daily, weekdays, weekly, custom,
  one-time, or an agent-written rule; only on the user's computer with Aside open; a missed
  run fires once on return, no backlog; unattended runs can't get new password approvals and
  show "Needs attention"; per-routine `MEMORY.md`; "runs in task" routines stay quiet when
  nothing changed; 3 active on Free. A Jun 2026 changelog line mentions event triggers and
  "inbox-driven wakes"; the docs describe time schedules only.
- **Comet**: none in the browser; Perplexity Computer Automations (official changelog, Oct
  2026) run in the cloud every 15 minutes to monthly or on events (new Gmail/Outlook email,
  Slack message, Calendar or Drive change); browser-driving tasks run "attended".

## Goal

- A routine is a saved prompt (18) plus a schedule or trigger, run by the agent as a
  background task (08) in an agent tab.
- Runs happen only while the browser is open; nothing runs in the cloud.
- A run never gets more permission than the user already gave; anything new waits for the
  user as "Needs attention".
- Quiet when nothing changed.

## Non-goals

- Running when the browser is closed (an optional "start at login" covers most of it).
- Cloud execution.
- Complex rules ("every second Tuesday unless …"); one-time, interval, daily, weekdays and
  weekly cover the common cases.

## What the user sees

### Making one

- From a message: hover a sent message → **Repeat…**, or say "do this every morning".
  The agent proposes a routine in a card in the transcript:

  > **New routine** — "List unread email that needs a reply"
  > Every weekday at 9:00 · Report only when something's new
  > **Create** · **Change** · **Cancel**

  **Change** opens the routine form.
- Routine form (panel view, reached from the chat menu → **Routines**): Name; What to do (the
  prompt, with `/` and `@` from 18); When: **Once** at a date and time / **Every** N minutes
  (at least 15) / **Daily** at a time / **Weekdays** at a time / **Weekly** on days at a time /
  **When** a trigger fires; Report: **Every run** or **Only when something's new**; Model.
- The agent can only propose a routine; the user's **Create** click makes it. The model has
  no tool that creates one by itself.

### Running

- A routine run is a background task (08): it opens its tabs in the agent tab group, doesn't
  take focus, and shows in the task list with the routine's name and a clock icon.
- Each routine has its own chat, listed under **Routines** in the chat menu; every run adds
  its answer there with a time heading. With "Only when something's new", a run that finds
  nothing adds a single folded line ("9:00 — nothing new").
- A notification (08) when a run reports something, and when one needs attention.

### Needs attention

When a run reaches something that needs the user — an approval it doesn't already have (a new
site to click on, a sensitive target, a made-up address, a consequential action), a sign-in,
a captcha — it stops there. The routine shows **Needs attention** in the routine list and the
task list, with the question it was about to ask. Opening it shows the normal question card;
answering yes continues the run from where it stopped. Unanswered after 12 hours, the run is
closed as "Skipped: needed you".

### Managing

Routines view: each routine with its schedule, last run ("Today 9:00 · reported 2 items" /
"Needs attention"), next run, and **Pause**, **Run now**, **Edit**, **Delete**. A global
**Pause all routines** at the top.

## Design

### Storage

`routines.json` in the profile:

```json
[{"id": "r1", "name": "Replies needed", "prompt": "…", "schedule": {"kind": "weekdays", "at": "09:00"},
  "report": "changes", "provider": "chatgpt", "model": "gpt-6.2-sol", "paused": false,
  "last_run": 1733560800, "next_run": 1733650800, "chat": 12}]
```

Schedules: `{"kind": "once", "at": "2026-12-08T09:00"}`, `{"kind": "every", "minutes": 60}`,
`daily`, `weekdays`, `{"kind": "weekly", "days": [1, 4], "at": "08:30"}`,
`{"kind": "trigger", "trigger": {...}}`. Times are local; `next_run` is recomputed on load and
after each run (daylight-saving changes go through the OS local time conversion).

New module `src/agent/routines.rs`: `Schedule::next_after(time)`, `due(now)`, load/save, and
the missed-run rule: if `next_run` is in the past when the browser starts or wakes, run once
now and schedule the next from now (no backlog).

### Timer

`Browser` gets a routine timer (`TIMER_ROUTINES`, once a minute, via `host.set_timer`), active
only while at least one routine is unpaused. On tick: for each due routine not already
running, start a background task (08) with the routine's prompt as the user message, the
routine's chat as the conversation, and a `Origin::Routine(id)` marker on the task.

At most 2 routine runs at once; others wait for a free slot. At most 1 run of the same routine.

### Triggers

A trigger is checked by a cheap poll, not by the model:

| Trigger | Check | Needs |
|---|---|---|
| New email | the connector's "messages since" query | 13 |
| Page changed | fetch the page in a hidden agent tab, `read_page`, compare a hash of the main text (or of a CSS-free text selection the user picked) | — |
| Calendar event soon | the connector's next-event query | 13 |

Poll intervals are at least 15 minutes for page checks. A trigger fire starts a run with the
trigger's details appended to the prompt ("Triggered by: new email from …, subject …").

### Unattended rules

In `policy.rs` terms, a routine run sets `unattended: true` on its task. Then:

- `Decision::Run` runs.
- `Decision::Ask(_)` doesn't show a live question with a waiting user; it pauses the task with
  `Phase::Asking` and marks the routine Needs attention (the same `Ask` struct, persisted so it
  survives a restart).
- Grants are the user's existing ones (`Grants::sites`), plus per-routine grants the user gave
  when answering one of its questions with "Always for this routine".
- `Approval::Consequential` and `Approval::Sensitive` always wait, even if answered before.

### Memory

A routine gets its own notes file (`memory/routines/<id>.md`, see 17), sent in its first
message, so "only when something's new" can be judged against what it reported last time. The
last run's answer is also kept in its chat, so the model can compare.

### Running at login

A setting **Start at login, hidden, so routines can run** (off by default):

- Windows: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` that starts the
  browser with `--background`, which creates no window until the user opens one; a
  notification-area icon (`Shell_NotifyIconW`) with **Open**, **Pause routines**, **Quit**.
- macOS: `SMAppService.mainApp.register()`; `--background` keeps the app without windows (the
  Dock icon stays, as with any app with no open windows).

Neither exists today (`src/win/mod.rs` and `src/mac/mod.rs` have no tray or login items).

### Limits

- At least 15 minutes between runs of a routine; at most 20 active routines.
- A run's step limit is the task limit (06); a run that hits it reports what it did.
- Each run's cost is shown in the routine's chat (tokens in, tokens out) where the provider
  reports usage.

## Safety

- The model can't create, edit or start routines; only the user can (the proposal card).
- An unattended run can never get a new permission without the user: every `Ask` waits.
- Routine runs work in their own agent tabs; they never act in a tab the user is looking at.
- Prompt injection risk is higher with nobody watching, so routine runs get the screening of
  11 on every page read, and a routine that hits a blocked injection pauses as Needs attention.
- Pausing all routines is one click in the panel and in the tray menu.

## Testing

- Unit (`routines.rs`): `next_after` for every kind, across a daylight-saving change and month
  ends; missed runs run once; at most 2 concurrent; 15-minute floor.
- Unit (`agent_run.rs`): an unattended task turns an `Ask` into Needs attention and resumes
  with the same call after yes.
- Headless (`tests/ui.mjs`): the routine form; the proposal card's Create/Change/Cancel; the
  folded "nothing new" line.
- Live: `live_routine_quiet` runs a routine twice against a fixture page; the second run
  reports nothing new.

## Open questions

- Should a routine be able to run on a page the user has open (for example, a dashboard they
  keep pinned) instead of always in an agent tab?
- How should routines appear if two windows or two browser processes are open?
- The trigger list depends on 13; a page-change trigger alone may be the first version.

## As built

Where the build differs from the design above, the code is right and this says how.

**Modules.** `src/agent/routines.rs` needs no browser and is unit tested with an injected clock
and zone: `Schedule` (`once`, `every`, `daily`, `weekdays`, `weekly`, `trigger`), its
`next_after(utc, zone)`, `check()` (the 15-minute floor, days 1–7 Monday first, an http(s)
page) and `describe()` ("Every weekday at 9:00"); `Routines` (the list, `paused_all`,
`at_login`) with `add`/`edit`/`delete`/`set_paused`/`run_now`, `settle(zone)` (recomputes every
next run on load, each tick, and so after sleep or a time zone change), `plan(now, busy,
running, zone)` (what to start now), `finished(id, Outcome)`, `needs`/`answered`/`expire`,
`grant`, `page_checked`, `to_ui`; `Notes` (`memory/routines/<id>.md`, the last 5 reports, one
line each). `src/browser/agent_run/routines.rs` is the browser side: the timer, starting runs,
page checks, the panel's messages and the proposal card.

**Time.** No date crate: a `Zone` gives the offset at an instant; `LocalZone` asks the system
(`SystemTimeToTzSpecificLocalTime` on Windows, `localtime_r` on macOS). A local time in a
daylight-saving gap runs at the first minute after it; a repeated hour runs once, the first
time. Each routine keeps a `base` (when its schedule counts from): an `every` routine counts
from its last run, not from creation, so a restart doesn't shift it.

**Missed runs and slots.** A run due while the browser was closed or the computer slept runs
once on the first tick (each minute while any routine is active), then counts from now. A
routine already running when it's due again skips that turn. At most 2 routine runs at once
(waiting for the user still holds a slot; the user's own tasks don't take routine slots, and
the 08 limit still applies to all tasks); at most 20 active routines.

**Storage.** `routines.json` is `{version, pausedAll, atLogin, routines: [...]}`; a bare list
(the shape above) is read too. Each routine also keeps `base`, `attention` ({question, since}),
`last` (its last run in words), `grants` (sites allowed "Always for this routine"),
`page_hash`, `fails` and `fired` (a trigger's detail until its run starts).

**A run.** `Origin::Routine(id)`, `background` and `unattended`, in the routine's chat. Each
run starts a fresh conversation in that chat (`history` cleared, tools fixed again; the rows
stay): its first message is `run_message` (the prompt, "Triggered by: …", the routine's notes
in `<routine_notes>`, and for "Only when something's new" an instruction to answer exactly
"Nothing new"). The row shows the run's time heading, not the prompt. A run gets the shared
site levels and the routine's `grants` as its task sites, nothing else, and never the tab the
user has open. Its answer's first line goes in the notes and the list; a "Nothing new" answer
folds the run's rows into one `RowKind::Quiet` row and notifies no one. Memory extraction (17)
is skipped for unattended runs.

**Needs attention.** `agent_ask` goes through `AgentUi::hold`: the run waits in
`Phase::Asking` with its `Ask` as usual, and the routine records the question
(`routines.json`). Answering (`take_answer`) clears it; "Always for this routine" (answer
`routine`, shown only on a routine's site question) keeps the origin with the routine.
`Sensitive`, `Consequential`, `CheckIn` and every other approval still ask each time.
An unattended run's step-budget check-in doesn't ask: the run stops and says what it did. Text
aimed at the agent (11) on a page an unattended run read makes its next step wait as
`Approval::Flagged { site }` ("Keep going" / "Stop here"). Unanswered after 12 hours the run is
stopped as "Skipped: needed you". The pending `Ask` itself is not persisted (a run can't
outlive the browser): after a restart the routine still shows the question, and opening it
clears it and opens its chat, where the interrupted run's **Continue** (06) picks it up.

**Triggers.** Only "Page changed" is built: the 13 connectors have no "messages since" or
"next event" polling yet, so the email and calendar triggers are left for later. A check opens
the page in a hidden agent tab that belongs to no task and runs a small script (not
`read_page`, not the model): the main text, or the smallest element holding the watched words,
whitespace-normalised and hashed (SHA-256). The first check only records the hash. An error
page, an HTTP status of 400 or more, or no text counts as a failed load; 3 in a row, or the
watched words gone, need attention. A page on a No access site can't be watched (refused when
saved, and needs attention if the level changes later).

**Making one.** The model's tool is `propose_routine {name, prompt, when: once|every|daily|
weekdays|weekly|page_changes, at, minutes, days, url, watch, report: changes|every}`, risk
Read: it adds a `RowKind::Proposal` row (the draft in `detail`) and nothing else; a routine's
own run can't propose. Create/Change/Cancel send `routineCreate`/`routineSave {row}`/
`routineCancel`. **Repeat…** sits beside **Save as prompt** on a sent message. In the form,
`/` and `@` work as in the composer; a mention keeps its label as text (a future run has no
tab to point at).

**Panel.** The chat menu lists routines under **Routines** (their chats aren't under Earlier)
with **Manage routines…**; the Routines view has each routine's schedule, last run, next run,
Pause/Resume, Run now, Edit, Delete (asks first; its chat stays), **Pause all routines** and
**Start at login, hidden, so routines can run**. Task rows of routines show a clock and say
"Needs attention".

**Start at login.** Windows: the `HKCU\…\Run` value `Browser` = `"<exe>" --background`; started
so, the window stays hidden behind a notification-area icon (click: open; right-click:
**Open**, **Pause routines**, **Quit**), and a notification click opens it. macOS:
`SMAppService.mainAppService` register/unregister (macOS 13+). A login item started that way
gets no arguments, so it opens its window like any start; `--background` given by hand keeps
it hidden until the Dock icon is clicked. There is no menu-bar item on macOS; Pause all is in
the panel. The macOS side is compiled (`cargo check --target aarch64-apple-darwin`) but not
run here.

**Timer.** `TIMER_ROUTINES` = 19, once a minute while any routine is active or a check is
under way.

**Tests.** `agent::routines` (20 unit tests: dates, both daylight-saving changes in a
US-Eastern zone, every kind across month and year ends, a zone move, the floor, JSON, missed
runs, slots, 20 active, pausing, editing and deleting mid-run, Run now, attention expiry, page
triggers and results, notes isolation, labels), `browser::agent_run::routines` (12: unattended
questions, per-routine grants, slots, the folded line, outcomes, fresh conversations,
proposals, No access pages, routine chats, writing between runs, the computer's zone), the
login command (Windows), `tests/ui.mjs` (the Routines view and chat menu, the form with every
kind of When, the proposal card, the folded line and task rows) in Chromium and WebKit, and
live `live_routine_quiet` (three runs against a fixture page: a report, "Nothing new", the
price change) and `live_propose_routine`.
