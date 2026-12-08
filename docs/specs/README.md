# Agent specs

What the agent is missing, measured against Comet (Perplexity) and Aside, broken into specs that
can each be built and shipped on their own. Research date: 2026-12-07. Claims about Aside come
mostly from its own docs and blog; claims about Comet's on-screen treatment come from reviewers
at different dates. Each spec flags which.

The trigger for this list: asked to put recent emails under their Gmail labels, the agent
worked one email at a time. Phase 1 fixes that class of task; it comes first because every
later spec (background tasks, routines, sub-agents) multiplies whatever one task costs.

## Order

| # | Spec | Phase | Size | Depends on |
|---|---|---|---|---|
| 01 | [Instructions and action feedback](01-instructions-and-feedback.md) | 1 Do the work well | S | |
| 02 | [Reading pages at scale](02-reading-at-scale.md) | 1 | M | |
| 03 | [Batch actions](03-batch-actions.md) | 1 | M | 01, 02 |
| 04 | [Working highlight](04-working-highlight.md) | 1 | M | |
| 05 | [Site skills](05-site-skills.md) | 1 | M | 01 |
| 06 | [Long tasks](06-long-tasks.md) | 1 | M | |
| 07 | [Steering and take over](07-steering-and-takeover.md) | 2 Control and parallel | M | 04 |
| 08 | [Background tasks](08-background-tasks.md) | 2 | L | 06, 07 |
| 09 | [Sub-agents](09-subagents.md) | 2 | L | 08 |
| 10 | [Site permissions](10-site-permissions.md) | 2 | M | |
| 11 | [Prompt-injection screening](11-injection-screening.md) | 2 | M | |
| 12 | [MCP client](12-mcp-client.md) | 3 Reach | L | 10 |
| 13 | [Google connectors](13-google-connectors.md) | 3 | L | 12 |
| 14 | [Files and outputs](14-files-and-outputs.md) | 3 | M | |
| 15 | [Signing in for the user](15-credentials.md) | 3 | L | 10 |
| 16 | [Several accounts on one site](16-accounts.md) | 3 | L | 08 |
| 17 | [Memory](17-memory.md) | 4 Remember and repeat | M | 06 |
| 18 | [Composer: saved prompts, @ mentions, history](18-composer.md) | 4 | M | |
| 19 | [Routines: scheduled and triggered tasks](19-routines.md) | 4 | L | 08, 18 |
| 20 | [Deep research](20-deep-research.md) | 4 | M | 09, 14 |
| 21 | [The browser as a tool for other agents](21-browser-for-other-agents.md) | 5 Other ways in | L | 08 |
| 22 | [Starting from a page](22-page-entry-points.md) | 5 | M | |
| 23 | [Voice](23-voice.md) | 5 | M | |

Sizes: S = a day or two, M = about a week, L = more than a week.

## Shared decisions

Contracts several specs rely on. Change one here and in every spec that names it.

- **Tools stay fixed for a conversation** (prompt caching, saved reasoning). New tools,
  connectors, MCP servers and modes apply to the next chat (12). Context that changes (site
  notes 05, memory 17, mentions 18, page selections 22) goes into the first user message or a
  tool result, never the system prompt.
- **Tool names:** `read_page {from, within}` and `read_list` (02), `act` (03),
  `ask_user_to` (07), `run_in_parallel` and `finish` (09), `mcp_<server>__<tool>` or an
  `mcp_<server>` namespace (12), `gmail_*` / `calendar_*` (13), `save_file`, `upload_file`,
  `wait_for_download` (14), `sign_in`, `fill_code`, `fill_card` (15), `list_profiles` and `open_tab {profile}` (16). The ChatGPT namespace
  for browser tools is `web_browser`; `browser` is reserved there.
- **Tasks (08):** per-run state lives in `Task { id, chat, run, … , parent, origin,
  unattended }` (`agent_run/tasks.rs`). `AgentUi.t` is the current task; code for another one
  runs in `Browser::with_task(id, …)`, and a new one starts with `Browser::start_task(Start
  { .. })`. Sub-agents (09) are tasks with a parent (they take no running slot, aren't listed
  or saved, and their questions show in the parent); routines (19) and outside agents (21) are
  tasks with an origin (`Origin::User`, `Origin::Routine(id)`, or `Origin::App { name, conn,
  direct }` for 21: `direct` when the app calls the tools itself, its session; otherwise a whole
  task it handed over). An `unattended` task (19, and an app's) never gets a yes it didn't have:
  every question waits for the user. Agent tabs belong to one task, live in
  an "Agent" group per space, and are parked off-screen but visible so they keep rendering.
  A background task acts only in tabs it holds; no task acts in a tab another busy task holds.
  A background task started with a separate sign-in (`Start.separate`, 16) has `Task.separate`
  and opens its tabs in its own temporary profile (`Task.own_profile`).
- **Profiles (16):** a tab's `profile: Option<ProfileId>` (None = main); saved ones are
  WebView2 profiles `p-<id>` / macOS data stores keyed by a random 16-byte id, temporary ones
  `t-<id>` (InPrivate; macOS: one non-persistent store per tab). Sign-in tabs (ChatGPT, MCP,
  Google) always open in main. `profiles::prefer_profile` orders a tab's profile's entries
  first, for the vault (15).
- **Approvals** extend `policy::Approval`: `SensitiveMany` (03), `CheckIn` (06), `Handoff`
  (07), `Fanout` (09), `CrossSite` (11), `McpServer` / `McpDestructive` (12), `SignIn` /
  `Card` (15), `Flagged` (19: an unattended run read text aimed at the agent), `Research` (20),
  `ShareTab` (21). Site levels Act / Read / Blocked and the global switches (10) are checked first.
- **On-page feedback** is drawn by the page script's overlay: the highlight, sweep and edge
  glow (04), the paused look (07). The browser window draws nothing over pages.
- **Site know-how vs memory:** how a site works lives in site notes (05, learned ones too);
  what's true of this user on a site lives in memory (17). Both are keyed by host.
- **One context type** reaches `agent_start`: `Context { Tab, Selection, Link, Image, Item,
  Space, Bookmark }` (22, used by 18).
- **Profile files:** `chats/` (06), `skills/` (05), `memory/` (17; `memory/routines/` holds
  routines' notes, 19), `prompts.json` (18), `routines.json` (19), `clients.json` (21: the
  Off/On switch and the apps the user answered, `{id, name, exe, first_seen, last_used,
  allowed}`), `vault.json` (15, secrets in the credential
  store), and the outputs folder `<Downloads>/Agent/` (14). Keys and tokens never go in any
  of them.
- **Timers:** `TimerId`s are fixed numbers in `browser.rs` (1–7) and beside the feature that
  owns one (`TIMER_ROUTINES` = 19).
- **Notifications:** `host.notify(title, body, task) -> bool` (08), used by 19 and 21; true when
  a click comes back as `WorkerEvent::NotificationClicked(task)`. `Browser::notify_task(Told)`
  decides whether the user needs telling.

## Not planned

- **Desktop app control** (Aside's Computer Use). Outside a browser's job, and a large new
  safety surface.
- **Getting past bot detection or solving captchas** (Aside does both). It breaks sites'
  terms; the agent hands captchas to the user instead (07).
- **Calling a site's private web requests directly** instead of using its pages (Aside, "when
  the normal path is blocked"). Brittle, and it sidesteps what the user can see and stop.
  Official APIs go through connectors (12, 13).
- **Letting the agent run arbitrary page JavaScript** (Aside's agent writes Playwright code).
  Batch actions (03) and structured reads (02) cover the bulk cases without giving the model
  a script engine inside the user's signed-in pages.

## How each spec is written

```
# NN. Title

Status: Proposed · Phase N · Size S/M/L · Depends on: NN, NN

## Problem
What goes wrong today, concretely (a task that fails or crawls, and why, in our code).

## What others do
Comet and Aside, briefly, with the source of each claim (docs, blog, reviewer).

## Goal
## Non-goals

## What the user sees
Step by step, with the actual words on screen.

## Design
- Tools the model sees: names, JSON parameters, what they return.
- Rust: which files and functions change; new types; how it fits the loop in
  `src/browser/agent_run.rs` and `src/browser/tools.rs`.
- Page script (`ui/agent-page.js`), panel (`ui/agent.*`), storage (`src/session.rs`).
- macOS: what differs (WebKit has no DevTools protocol here; clicks go through the page script).

## Safety
How it passes the rules in `src/agent/policy.rs`, and what it must never do.

## Testing
Unit tests, headless tests (`tests/*.mjs`), and live tests (`src/agent/live.rs`).

## Open questions
```

Words in the UI follow the existing panel: short, plain, no product name.
