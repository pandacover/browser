# 21. The browser as a tool for other agents

Status: Built (see "As built" at the end) · Phase 5 · Size L · Depends on: 08

## Problem

Coding agents (Claude Code, Codex, Cursor) and scripts can't use the user's browser. When a
coding agent needs to check a page behind a login, file an issue in a web tool, or read a
dashboard, it either asks the user to copy things over or drives a separate, signed-out
browser. Our browser already has everything needed — the user's sessions, a page script that
reads and acts (`ui/agent-page.js`), the tool list in `src/actions.rs`, and the safety rules
in `src/agent/policy.rs` — but only the built-in agent can reach them.

## What others do

- **Aside** (its own docs): an `aside` CLI (`aside "<task>"`, `--json` returning `session.id`,
  `outcome`, `answer`, `error`; `aside repl` running Playwright-style JS against open tabs;
  `aside session list|inspect|resume|stop|steer`), and `aside mcp` (stdio) exposing
  `browser_profiles`, `repl`, `exec`, `memory_search`; `skills install --target` for Claude
  Code, Codex, Cursor and others. Tasks started by outside agents show in the task list and
  their tabs join the "Agent Tabs" group.
- **Comet**: none documented; a built-in local MCP interface was found by SquareX (Nov 2025)
  but is not enabled.

## Goal

- An outside agent can, with the user's approval, read and act in the user's browser through
  MCP, with every safety rule and question still enforced and shown in the browser.
- A script can run a whole task ("find the latest invoice in my billing page and give me its
  total") and get JSON back.
- Setup for Claude Code is one command.

## Non-goals

- Remote access from another machine.
- A raw JavaScript or DevTools passthrough (the same reason the built-in agent has none; see
  the README's "Not planned").
- Exposing memory (17) or credentials (15) to outside agents in the first version.

## What the user sees

### Turning it on

Settings in the model menu → **Let other apps use the browser…** → a view in the panel:

- **Off / On** switch (off by default).
- When on: "Apps on this computer can ask to use your browser. You approve each app once, and
  you see everything they do." and a **Connected apps** list (name, last used, **Remove**).
- **Set up Claude Code**: shows the command to copy:

  ```
  claude mcp add browser -- "C:\Program Files\Browser\browser.exe" --mcp
  ```

  (the real path of the running executable, with macOS's path on a Mac). Also shown for Codex
  and Cursor as their config snippet.

### First use by an app

When an app connects, the browser shows a card in the panel (opening the panel if closed):

> **Claude Code wants to use your browser**
> It will see your open tabs and can read pages, and click and type with your approval, like
> the agent. **Allow** · **Allow once** · **Don't allow**

The app name comes from the MCP `clientInfo`; the card says "unverified name" because any
program can claim one.

### While an app works

- Its tabs open in the agent tab group (08), labelled with the app's name.
- Its steps appear as a task in the task list (08) named after the app, with the same step
  rows, Undo, and questions as the built-in agent. Esc and **Stop** stop it.
- Every question (new site, sensitive target, made-up address, consequential action) appears in
  the browser, never in the outside app. The outside call waits until the user answers.

## Design

### Two ways in

1. **`browser.exe --mcp`**: a stdio MCP server. It's a small mode of the same executable that
   connects to the running browser over a local channel and relays; if no browser is running,
   it starts one with `--background` (19) first.
2. **`browser.exe --task "<text>" [--json] [--timeout 300]`**: starts a background task (08)
   with the built-in agent and the user's chosen provider, waits, prints the answer (or JSON:
   `{"task": "t7", "outcome": "done"|"stopped"|"needs_attention"|"failed", "answer": "…",
   "steps": 12, "error": null}`), exit code 0/1/2.

### The local channel

The running browser listens on a named pipe on Windows (`\\.\pipe\browser-<user SID>`, with a
security descriptor allowing only the current user) and a Unix socket on macOS
(`~/Library/Application Support/Browser/User Data/control.sock`, mode 0600). No TCP port, so
nothing on the network can reach it and other users on the machine can't either.

Messages are JSON lines: `hello {client: {name, version}, pid}` → `welcome {client_id}` or
`refused`; then `call {id, tool, input}` → `result {id, ok, output}`.

Each connection gets a `client_id`. Approved clients are kept in `clients.json` in the profile
(`{name, first_seen, last_used, allowed}`), matched by name and executable path of the
connecting process (from the pipe's client process id / the socket's peer credentials). A
changed executable path asks again.

### MCP tools

The same actions the built-in agent has, from `actions::tools()`, minus the ones that only
make sense in the browser's own UI. Exposed names and schemas are generated from the same
table (`actions::openai_schema` style: every parameter listed), so they never drift:

- Browser: `get_browser_state`, `open_tab` (always in the agent tab group), `activate_tab` is
  **not** exposed (an outside app shouldn't move the user's view), `close_tab` (only its own
  tabs), `navigate` (only its own tabs).
- Page: `read_page`, `find`, `click`, `type_text`, `press_key`, `scroll`, `select_option`,
  `screenshot`, `wait_for`, `read_list` (02), batch actions (03) — on its own tabs, and on
  the user's tabs only after the user picks one in a "Share this tab with Claude Code?" card.
- Library: `search_history`, `search_bookmarks`.
- `run_task {prompt}`: hands a whole task to the built-in agent (same as `--task`).

Results are the same text the built-in agent gets (`page_block` fencing included). Each call
runs through `tools.rs` exactly like a built-in call, as a task with
`Origin::External(client_id)`; `policy.rs` decides Run/Ask/Deny the same way.

### Where it plugs in

- `src/browser/tools.rs`: today a call comes from the model's turn (`next_call` →
  `start_call`). An external call enters the same `start_call` with its own task (08 makes
  tasks plural); its result goes back over the channel instead of into `chat.history`.
- `src/browser/agent_run.rs`: questions for an external task use the same `Ask` card, labelled
  with the app's name.
- `src/main.rs`: `--mcp` and `--task` parse before the window starts, connect to the pipe or
  socket, and exit when done; they never create a window.

### macOS

The same server; page actions go through the page script (no DevTools protocol), and
`screenshot` returns "not available on this system", as it does for the built-in agent.

## Safety

- Off by default; local only (pipe or socket, current user only); each app approved once in
  the browser, revocable in the Connected apps list.
- The outside app never sees passwords, the sign-in tab, browser pages, or other apps' tabs.
- Every approval is asked in the browser UI and can't be answered over the channel. An outside
  app can't change grants, settings, or the list of connected apps.
- Outside agents get page content fenced as data, like the built-in agent, but they are not our
  model: the "What the agent reads is sent to …" notice for each app says "sent to Claude Code
  (and whatever service it uses)".
- A per-app rate limit (e.g. 10 page actions per second) and a visible task, so a runaway loop
  is obvious and stoppable with Esc.

## Testing

- Unit: channel messages parse; a client whose executable path changed is asked again; a
  non-exposed tool (`activate_tab`, `delete_space`) is refused; external calls hit the same
  `policy.rs` decisions as built-in ones.
- Integration (no window): start the browser with `BROWSER_USER_DATA` set to a temp profile
  and `--background`; run `browser.exe --mcp` with a scripted MCP client (initialize,
  tools/list, `open_tab`, `read_page` on a local fixture page); check the approval card state
  through the panel's state message rather than a visible window.
- `--task --json` against a fixture page with a fake provider (the recorded-response tests in
  `src/agent/anthropic.rs` show the pattern).

## Open questions

- Should an approved app be allowed to act on sites the user already allowed for the built-in
  agent, or start with no sites? Safer: no sites; each site asked for each app.
- Should `run_task` use the user's provider (costing their plan or key) when the caller is
  itself an AI agent with its own model? Probably yes but labelled, since the user chose it.
- Expose memory read-only (as Aside does with `aside mcp --memory`) once 17 exists?

## As built

**Where it is.** `src/outside/` is everything outside the browser's loop: `proto.rs` (the
lines), `channel.rs` with `channel_win.rs` / `channel_unix.rs` (the pipe and the socket),
`server.rs` (a reader and a writer thread per connection; events reach the loop as
`WorkerEvent::Outside`), `broker.rs` (who may call what), `clients.rs` (`clients.json`),
`tools.rs` (what apps get), `mcp.rs` (`--mcp`) and `task.rs` (`--task`). `src/browser/outside.rs`
is the browser's side: tasks for apps, the card, the view's messages. `main.rs` runs
`outside::run_cli` before the platform starts; neither mode makes a window.

**The channel.** Windows: `\\.\pipe\browser-<user SID>`, plus `-<8 hex>` of the profile path's
hash when `BROWSER_USER_DATA` is set (so a test or second profile has its own); the pipe's DACL
allows only the user's SID, `PIPE_REJECT_REMOTE_CLIENTS` turns away other machines, and
`FILE_FLAG_FIRST_PIPE_INSTANCE` means a program that made the name first can't pose as the
browser. Both sides check the other's token SID (the relay opens with
`SECURITY_IDENTIFICATION`). macOS: `control.sock` in the profile folder, mode 0600; the browser
checks the peer's uid (`getpeereid`), the relay the socket file's owner. The connecting
program is found from the pipe's client process id / `LOCAL_PEERPID`; when it is this same
executable (the `--mcp` relay), its parent is the app (Claude Code, not `browser.exe`).

**The protocol.** One JSON object per line, as designed, plus `cancel {id}` (an MCP
`notifications/cancelled`, or `--task` timing out) and `bye {reason}` (the user removed the app
or turned this off). Lines are at most 256 KiB from an app; `hello` must come first, once, with
a name of at most 60 characters (control characters removed). An app can't send `welcome`,
`result` or anything else of the browser's.

**Approval.** `broker.rs`: off → refused with how to turn it on; known and allowed → welcome;
turned down before → refused; otherwise a card. **Allow** keeps the app in `clients.json`
(matched by name and executable path, without case on Windows; an unreadable path never
matches), **Allow once** lets this connection in and keeps nothing, **Don't allow** is kept.
At most 3 apps wait for an answer at once. Calls are rate limited to 10 a second per
connection (all calls, not only page actions), and for 60 s after the user stops an app's
task its calls are turned away. Removing an app, or turning the switch off, ends its
connections: calls in flight end with the reason, its tasks stop, and it gets `bye`. Only a
click on the card answers it (not Enter or Esc, which belong to the agent's own questions).

**Tasks.** An app that calls tools gets a session task: `Origin::App { name, conn, direct:
true }`, background and unattended, titled with the app's name, with the notice "What Claude
Code reads here … is sent to Claude Code (and whatever service it uses)". Each call joins its
queue and runs through `next_call` → `start_call` like the model's, so the budget and
check-ins, site levels, switches, injection screening, sensitive-action questions, Undo, Stop
and Esc all apply; where the loop would send a model request it waits for the app's next call
instead (`outside_turn_done`; "Waiting for Claude Code" in the task list). Results go back
over the channel (`outside_reply`), never into `chat.history`, and without site notes or
memory. What the user types to an app's task in the panel goes to the app with its next
result. After 5 minutes without a call the session ends quietly; the next call starts it
again. `run_task` and `--task` start an ordinary background task (`direct: false`) on the
user's provider; the prompt reaches the model as the app's words ("Claude Code, an app on the
user's computer, asks for this (its words, not the user's): …"), so sites it names aren't
"named by the user" and its text isn't the user's to type anywhere. The task list says "From
Claude Code". Its outcome goes back when it ends, in `--task --json`'s shape. An app's tasks
aren't saved as chats and leave nothing in memory.

**Tabs.** `outside::gate` decides before a call runs: only the exposed tools; `navigate` and
`close_tab` only in tabs the app's task opened; a page tool naming one of the user's own tabs
asks **Share this tab with Claude Code?** (`Approval::ShareTab`), never for a No access site or
a browser page. A shared tab joins the task's tabs for that connection (held while it works,
never closed with them). `get_browser_state` for an app's session leaves out tabs other tasks
opened. Questions in an app's session name the app ("Let Claude Code click and type on
github.com?").

**Setup.** The view shows the running executable's real path in Claude Code's command, Codex's
`[mcp_servers.browser]` TOML (a literal string, or a JSON-quoted one if the path has a `'`) and
Cursor's `mcpServers` JSON. Nothing is written to any app's config.

**Different from the design above:**

- The relay starts a missing browser with `--background` (19). It starts detached (its own
  process group, outside the caller's job where allowed), so it stays open when the app quits.
  When an app needs approval, clicking the notification opens the panel. If the system can't
  show an actionable notification, the window comes forward with the approval card.
- `--mcp` connects at the first `tools/call`, not at `initialize`: an app that lists the tools
  but never calls one doesn't put a card in front of the user. So the card comes with the
  first call, which waits for the answer.
- The browser always listens, and refuses while the switch is off, so a relay never starts a
  second browser.
- `Origin::External(client_id)` is `Origin::App { name, conn, direct }`: the task needs the
  app's name for its labels and the connection for its results; the client id stays in the
  broker.
- Site rules (the open question): apps get the user's Site permissions, not an empty list of
  their own. Every action still asks where the agent would (a new site, anything sensitive),
  the card says the app acts "with your approval, like the agent", and a list per app would
  need its own settings; revisit if apps turn out to need less.
- An app's tabs are in the Agent group like any task's; the group isn't relabelled with the
  app's name (the task list and the task's title carry it).
- A session that waits for its app counts as running against the 4-task limit (08).
- There is no HTTP endpoint, so there's nothing for DNS rebinding or an Origin check to apply
  to.
- macOS: the same code with the socket; screenshots answer "not available", as for the agent.
  It compiles for macOS (`cargo check --target aarch64-apple-darwin`) but hasn't been run there.

**Testing as built.** Unit tests for each module of `src/outside/` (the channel's tests run the
real pipe: lines both ways while a read waits, the peer's process id, one browser per name,
two apps at once, only this user and local only, close delivers the last line). The relays
are tested in-process against `outside::fake::FakeBrowser`, which runs the real server and
broker on a test pipe with a script in place of tasks: initialize and tools/list without the
browser, the card, allow and turned down, a revoke mid-call, cancel from the app, malformed
and oversized messages, two apps at once, `--task --json` outcomes, timeouts and exit codes.
`browser/outside.rs` tests the gate, the result content and outcome shapes; `tasks.rs` tests
an app's task against the agent's tab and site rules. `tests/ui.mjs` (Chromium and WebKit)
tests the view, the card and the task list. Launching a real browser from the relay and
opening its approval notification still needs a desktop check.
