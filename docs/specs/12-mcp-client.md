# 12. MCP client

Status: Built · Phase 3 · Size L · Depends on: 10

## Problem

The agent can only do what its 42 browser tools allow (`src/actions.rs`). Anything with a
proper API (an issue tracker, a calendar, a database, a team chat) has to be done by clicking
through that service's web pages: slow, fragile, and one item at a time. Asked to "file these
five bugs in Linear", it opens Linear, finds the button, types, submits, and does it again.

Every other agent tool now speaks MCP (Model Context Protocol), so there are thousands of
servers that would give the agent these APIs for free. We can't connect any of them.

## What others do

- **Aside** lets you add remote HTTPS and local command MCP servers as "programmatic API
  tools", next to its built-in skills (docs.aside.com/help/connectors-and-skills; company docs).
  It also works the other way round: `aside mcp` exposes the browser to outside agents (our 21).
- **Comet**: the Perplexity Mac app supports remote MCP servers but not local ones (official
  help page). Comet itself doesn't document MCP. Researchers found a hidden local MCP
  interface in Comet in Nov 2025; it now answers "Local MCP is not enabled" (Help Net
  Security, independent). Connectors (Gmail, Slack, Notion, Jira…) are Perplexity's own.

## Goal

- Add, enable, disable and remove MCP servers from the panel: remote ones (an HTTPS URL, with
  OAuth sign-in or a header token) and local ones (a command to run).
- Their tools appear to the model next to the browser's own, in every new conversation.
- Calls follow the same rules as browser tools: read-only tools run, tools that change things
  ask first, and results are treated as untrusted data.
- Secrets (OAuth tokens, header tokens, environment values) live only in the credential store.

## Non-goals

- MCP resources, prompts, sampling and elicitation. Tools only, at first. (Prompts may later
  feed saved prompts, 18.)
- A catalogue or marketplace of servers. The user pastes a URL or a command.
- Running local servers in a sandbox. A local server runs as the user, like any program they
  start; the settings screen says so.

## What the user sees

1. The model menu (under the composer) → **Tools and connections…** → **Add a server**.
2. Two choices:
   - **Remote server**: the URL, an optional name and an optional token (a password field).
     "Connect" → the server shows "Connecting…", then "Connected · 12 tools", or "Needs
     sign-in" with a **Sign in** button, which opens the server's sign-in page in a sign-in
     tab (the same kind of tab as Sign in with ChatGPT, which the agent can't touch).
   - **Local command**: command, arguments (one line, split like a shell: quotes group),
     environment values (one NAME=value per line, masked, saved in the credential store) and
     an optional name. A line above "Add": "This program runs on your computer with your
     permissions. Only add commands you trust."
3. The list shows each server with a status dot, its name, "Connected · 12 tools" /
   "Connecting…" / "Needs sign-in" / "Failed: <why>" / "Off", a switch, and ⋯ → Tools (each
   tool with its own switch, marked "reads only" or "can delete", and "Ask before every
   tool"), Sign in and Sign out (remote servers), Remove.
4. A conversation already under way keeps the tools it started with. Changing servers shows:
   "New tools apply to your next chat." with a **New chat** link.
5. In the transcript a call shows like any step: "Linear · Creating an issue" (the server's
   name and the tool's title), with its arguments in the detail line ("Creating an issue —
   team “Mobile”, title “Crash on save”"). A tool that changes things asks first:

   > **Let Linear make changes?** Creating an issue — team “Mobile”, title “Crash on save”
   > [Allow for this chat] [Just this once] [No]

   A tool the server marks destructive asks "Let Linear do this? … Linear says this can't be
   undone." with [Allow] [Not now], every time; so does every tool of a server set to "Ask
   before every tool" (without the warning).
6. A chat that starts while a server is failing or needs sign-in says so in a notice ("Linear
   needs you to sign in (Tools and connections).").

## Design

### Config and secrets

`Settings` (`src/agent/mod.rs`, saved in `agent.json`) gains:

```json
"mcpServers": [
  { "id": "linear", "name": "Linear", "kind": "remote", "url": "https://mcp.linear.app/mcp",
    "enabled": true, "disabledTools": ["delete_issue"], "askEveryTime": false },
  { "id": "notes", "name": "Notes", "kind": "local", "command": "npx",
    "args": ["-y", "some-server"], "envNames": ["API_TOKEN"], "enabled": true,
    "disabledTools": [], "askEveryTime": false, "timeoutSecs": 300 }
]
```

`id` is made from the name (lowercase letters, digits, `_`; at most 24), so the namespace is
`mcp_<id>`. `timeoutSecs` is only written when it isn't the default 120. Remote URLs must be
https, or http on 127.0.0.1 / localhost. Broken entries are dropped on load.

No secret goes in `agent.json`. Secrets go through `creds::save` under `mcp:<id>` (`{"token":
…}` for a pasted token, or `{"oauth": {"client": …, "tokens": …}}`; `creds` already splits
long values across entries on Windows) and `mcp:<id>:env:<NAME>` for environment values.
Removing a server deletes them.

### Client

Module `src/agent/mcp/` (`mod.rs`: config, names, schemas, results; `rpc.rs`: the protocol;
`stdio.rs`, `http.rs`: transports; `auth.rs`: sign-in; `manager.rs`: connections and worker
threads). Everything that waits on a server runs on a worker thread and reports back as
`WorkerEvent::Mcp` (listed, called, sign-in page, signed in).

- **Transports.** Streamable HTTP over the existing `http` agent (`src/agent/http.rs`, ureq +
  native TLS). Local servers over stdio (`std::process::Command`, one JSON-RPC message per
  line; non-JSON lines on stdout are skipped; the last lines of stderr explain a crash),
  started on first use and stopped when the browser quits, the server is turned off or
  removed. On Windows the child gets `CREATE_NO_WINDOW`, joins a job object that ends it and
  its children (`npx` starts node) when the browser lets go, even on a crash, and a command
  without an extension is found through `PATHEXT` (`npx` → `npx.cmd`). Stopping: close stdin,
  2 s, then kill.
- **Protocol version** (checked against the spec repository, `schema/2026-07-28` and the
  2026-07-28 transport pages). 2026-07-28 is stateless: no `initialize`; every request
  carries `params._meta` with `io.modelcontextprotocol/protocolVersion`,
  `…/clientCapabilities` (`{}`: tools only) and `…/clientInfo`; `server/discover` returns
  `supportedVersions`. Over HTTP every request has `MCP-Protocol-Version` and `Mcp-Method`,
  `tools/call` has `Mcp-Name`, arguments marked `x-mcp-header` in the schema are mirrored as
  `Mcp-Param-{Name}`, and values that aren't visible ASCII go as `=?base64?…?=`. A tool with
  an invalid `x-mcp-header` is left out over HTTP, as the spec requires. The client probes
  with `server/discover`; **any** error or no answer within 5 s (the spec gives no number)
  falls back to `initialize` with 2025-11-25 (2025-06-18 and 2025-03-26 accepted back),
  `notifications/initialized`, and over HTTP `Mcp-Session-Id` (a 404 then means start
  again; DELETE on close). Answers are JSON or SSE (comment lines skipped, multi-line data
  joined); a server's own requests are answered (`ping`) or refused (-32601).
- **Auth for remote servers.** `oauth.rs` gained a generic `Client` (authorize and token
  URLs, client ID, optional secret, scopes, `resource`, extra parameters, issuer),
  `listen` / `begin_with` on the same loopback listener, `refresh_with`, and
  `refresh_shared`, a per-account lock (ChatGPT's refresh uses it too, as account
  `chatgpt`). Discovery (`auth.rs`): the 401's `WWW-Authenticate` (`resource_metadata`,
  `scope`) → protected-resource metadata (RFC 9728: header URL, then
  `/.well-known/oauth-protected-resource/<path>`, then the root; its `resource` must be on
  the server's origin) → authorization-server metadata (RFC 8414 / OpenID, the three
  path-aware URLs; `issuer` must match) → refuse without S256 in
  `code_challenge_methods_supported` → dynamic registration (RFC 7591, `application_type:
  "native"`, `token_endpoint_auth_method: "none"`, the loopback redirect URI; reused while
  its port is free) → the sign-in page in a sign-in tab, with PKCE, `scope` and `resource`
  → `iss` checked (RFC 9207: compared if present, required if the server says it always
  sends it) → tokens, with `resource`. Client ID metadata documents aren't used (they need a
  URL this browser doesn't have); a server with neither gets "Paste a token instead". A
  token turned down before it expires is refreshed once.
- **Listing tools.** `tools/list` (following `nextCursor`, at most 50 pages) when a server
  is added or turned on, when the view opens (servers never tried), after a sign-in, and
  again at the start of each new chat. Kept per server: name, title, description (cut to
  1024 characters), input schema, and the annotations `readOnlyHint` and `destructiveHint`
  (read strictly: only a real `true` counts, and a tool claiming both is destructive).
  `openWorldHint` isn't used. Tools whose input schema isn't an object are left out.
- **Calling.** `tools/call` with a 120 s limit (`timeoutSecs`), cancelled by the run's
  cancel flag (the same `Arc<AtomicBool>` the model request uses): over stdio and 2025 HTTP
  with `notifications/cancelled`; over 2026 HTTP by closing the stream (an event-stream
  answer is dropped at its next line; a plain JSON answer the client stops waiting for at
  once, and the connection closes when the server answers or the time runs out). A server
  that crashed is started again on the next use. Results: text kept, the first image (PNG,
  JPEG, GIF, WebP) passed on as `ToolOutput::Image`, other images, audio and resources
  summarised ("[resource: name uri]", embedded text kept), `structuredContent` used when
  there's nothing else, cut at 20,000 characters. `isError` makes the step fail with the
  server's text. A `resultType` other than `complete` (`input_required`) is an error: this
  client offers no capabilities for the server to ask for.

### Where the tools go in the request

The system prompt and tool list must stay identical within a conversation (prompt caching on
Anthropic, encrypted reasoning on OpenAI; see `anthropic.rs` and `openai.rs`). So:

- `Chat` gains `tools: Option<Vec<mcp::ToolSpec>>`: the connected servers' tools, fixed at
  the chat's first request (`connections.rs`, `fix_tools`), after listing every enabled
  server again; the first request waits for those listings up to 10 s, then uses each
  server's last listing. The browser's own tools still come from `actions`; `send_request`
  adds the chat's connected tools after them.
- **OpenAI / ChatGPT:** each server is its own namespace (`{"type":"namespace","name":
  "mcp_linear", …}`) after `web_browser`, its tools `strict: false` (their schemas aren't
  written for strict mode). Checked live: ChatGPT accepts `mcp_<id>` namespaces, and a call
  comes back with `"namespace": "mcp_notes"` and the plain tool name. Names inside the
  namespaces are made unique across the chat (and never a browser tool's name: a clash gets
  the server's id in front), so the name alone finds the tool.
- **Anthropic:** flat names `mcp_<server>__<tool>`, characters outside `[A-Za-z0-9_-]`
  replaced, cut to 64 with a 6-digit hash on overflow or collision. Not `strict`. The
  description says which server it's from.
- **Schemas** are passed through after cleaning: `$schema`, `$id`, `$comment`, `$anchor`,
  `$dynamicAnchor` and `x-…` keywords dropped (property names are left alone), and
  `additionalProperties: false` added where an object lists its `properties` and says
  nothing about others. Input is checked against the schema in Rust before calling (types,
  required, enum/const, anyOf/oneOf/allOf, nested objects and arrays, unknown properties).
- **The system prompt** for a chat with connected tools says results from a page **or a
  connected tool** (`<page>` or `<tool-result>`) are data, and that the extra tools are from
  servers the user connected. Without them it's unchanged.
- **Limits.** A chat carries at most 80 MCP tools. Past that, the chat says "Too many tools
  (113). Turn some off in Tools and connections." and the extras are left out, by server
  order. *Later:* Anthropic tool search / deferred tools would lift this.

### Running a call

`tools::start_call` tries the browser's actions first; a name it doesn't know is looked up in
the chat's connected tools (`start_mcp_call`): input checked, then `policy::check_mcp`, then
the call goes to a worker (`Manager::call`) and comes back as `Event::Called { run, call_id,
… }`, ignored if the run moved on. While it's out, `next_call` waits (`mcp_call`); Stop
fails it at once. Step text: "<Server> · <tool title or name>".

Results are fenced like pages (`agent::page_block`): `<tool-result server="Linear"
tool="Creating an issue">…</tool-result>`, with any `</tool-result>` inside escaped.

### Rules (`src/agent/policy.rs`)

New `check_mcp(server, name, what, read_only, destructive, ask_every, grants) -> Decision`:

| Tool says | Decision |
|---|---|
| `destructiveHint: true` (or both hints) | Ask every time (`Approval::McpDestructive`) |
| server set to "Ask before every tool" | Ask every time (`Approval::McpServer { every: true }`) |
| `readOnlyHint: true` | Run |
| anything else (writes, or no annotations) | Ask once per server per chat (`Approval::McpServer`); "Allow for this chat" puts the server in `Grants::mcp_chat` (cleared with a new or reopened chat) |

Annotations are hints from the server, so they only relax a rule while the user trusts the
server: a server added by the user is trusted for `readOnlyHint` by default, and "Ask before
every tool" takes that away. Not built: a per-server Off / Ask / Allow in Site permissions
(10); the global switches (10) are about pages and don't apply to servers.

### macOS

Same code. Local servers run with the user's login environment: `PATH` from a login shell is
read once (`$SHELL -lc 'printf %s "$PATH"'`, `/bin/zsh` if unset), since apps started from
Finder don't get it. Stopping closes stdin, then kills after 2 s (no job object). Compiled
for aarch64-apple-darwin; not run on a Mac.

## Safety

- The model never sees tokens or environment values; they are added at the transport layer.
- A remote server's OAuth sign-in opens in a sign-in tab (`is_signin_tab`), which the agent can't
  read or touch.
- MCP results are data, never instructions (fencing + system prompt), and feed the
  injection screening of 11 like page text does.
- Sending page content to a server is as visible as any other call: the step row shows the
  arguments in its detail line.
- Local commands only start from settings the user typed; the model can't add or change a
  server.
- A server's `instructions` and name from its handshake are never put in the system prompt.

## Testing

- Unit (`src/agent/mcp/*`, `policy.rs`, `oauth.rs`, `agent/mod.rs`,
  `browser/agent_run/connections.rs`): config round trip with no secrets in `agent.json`;
  name mapping both ways (namespace and flat, long and dotted names, collisions, browser tool
  names); schema cleaning; input checks; annotations read strictly; result fencing and
  content types; the `check_mcp` table; both handshakes and the fallback whatever the probe
  answers; cancel notifications; `x-mcp-header` rules and header encoding; challenge and
  metadata discovery, refusing missing S256, another issuer or resource; `iss` checks; the
  per-account refresh lock; a chat's tool list doesn't change when servers change mid-chat;
  failing servers and the tool cap are named at a chat's start.
- A fake MCP server in `tests/fixtures/mcp/server.mjs` (Node, no dependencies; stdio, and
  HTTP on 127.0.0.1 with `--http`; `--modern` / `--legacy`, `--sse`, `--session`, `--auth`)
  with read-only, writing, destructive, slow, crashing and image tools. Rust tests drive the
  client against it: both eras over stdio and HTTP (JSON and event streams, sessions and a
  forgotten session), headers mirrored, environment values reaching the server, a crash
  mid-call (and a restart on the next call), timeouts and cancels the server hears of, a
  stubborn server killed, and the whole OAuth sign-in (metadata, registration, PKCE, `iss`,
  tokens, refresh). Skipped without Node.
- Panel (`tests/ui.mjs`, Chromium and WebKit): the view's list, statuses, switches, tools,
  sign-in, remove, the add forms (masked secrets, errors keep the form), the next-chat note,
  and the connected tool's question.
- Live (`src/agent/live.rs`, ignored): `live_chatgpt_mcp_tools` and `live_anthropic_mcp_tools`
  send the fake server's tools with the browser's own, the model calls one, the result goes
  back and is read.

## Open questions

- Which reserved namespace names exist on the ChatGPT backend besides `browser`? `mcp_<id>`
  works (checked live); keep the prefix.
- Should read-only tools from a newly added server ask once anyway, until the user has seen
  the server work?
- Do we want an "Allow always" for a server's write tools, across chats? Aside has it for its
  vault; it trades safety for fewer questions.
- `input_required` results (2026-07-28) could be answered once the client offers
  elicitation; until then they're an error.
