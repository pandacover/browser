# 12. MCP client

Status: Proposed · Phase 3 · Size L · Depends on: 10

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

1. Panel menu (⋯) → **Tools and connections** → **Add a server**.
2. Two choices:
   - **Remote server**: a URL field. "Connect" → if the server needs sign-in, a sign-in tab
     opens (the same kind of tab as Sign in with ChatGPT, which the agent can't touch). Done
     shows "Connected · 12 tools".
   - **Local command**: command, arguments, and environment values (values are masked and
     saved in the credential store). A line under it: "This program runs on your computer
     with your permissions. Only add commands you trust."
3. The list shows each server with a switch, its tool count, a status dot (connected / needs
   sign-in / failed with the error) and ⋯ → Tools (each tool with its own switch), Sign out,
   Remove.
4. A conversation already under way keeps the tools it started with. Changing servers shows:
   "New tools apply to your next chat." with a **New chat** link.
5. In the transcript a call shows like any step: "Linear · Creating issue “Crash on save”".
   A tool that changes things asks first:

   > **Let Linear make changes?** Create issue “Crash on save” in Mobile.
   > [Allow for this chat] [Just this once] [No]

## Design

### Config and secrets

`Settings` (`src/agent/mod.rs`, saved in `agent.json`) gains:

```json
"mcpServers": [
  { "id": "linear", "name": "Linear", "kind": "remote", "url": "https://mcp.linear.app/mcp",
    "enabled": true, "disabledTools": ["delete_issue"] },
  { "id": "fs-notes", "name": "Notes", "kind": "local", "command": "npx",
    "args": ["-y", "some-server"], "envNames": ["API_TOKEN"], "enabled": true }
]
```

No secret goes in `agent.json`. Secrets go through `creds::save` under `mcp:<id>` (OAuth
tokens as JSON, like `creds::CHATGPT`, which already splits long values across entries on
Windows) and `mcp:<id>:env:<NAME>` for environment values.

### Client

New module `src/agent/mcp.rs`, on worker threads like `worker.rs`:

- **Transports.** Streamable HTTP over the existing `http` agent (`src/agent/http.rs`, ureq +
  native TLS). Local servers over stdio (`std::process::Command`, JSON-RPC lines), started on
  first use and stopped when the browser quits or the server is disabled. On Windows the child
  gets `CREATE_NO_WINDOW` so no console flashes.
- **Protocol version.** The current revision is 2026-07-28, which made the core stateless:
  no `Mcp-Session-Id`, and each Streamable HTTP request carries `Mcp-Method` and `Mcp-Name`
  headers. Many servers will still speak 2025-11-25 (session header, initialize handshake). The
  client sends the newest version it knows and falls back to what the server answers. *To
  verify against the spec text before building:* header names, the fallback negotiation, and
  whether SSE responses still need handling for older servers.
- **Auth for remote servers.** OAuth 2.1 with PKCE through the loopback listener we already
  have (`src/agent/oauth.rs`: `begin`, `SignIn::finish`). That code is written for OpenAI
  (fixed authorize URL, `dynamic_agent_client`, port 1455); it becomes generic, taking the
  authorization server's metadata (discovered from the server's protected-resource metadata),
  dynamic client registration when offered, and the `resource` parameter. Per 2026-07-28 the
  client checks `iss` on the authorization response (RFC 9207). A server can instead take a
  header token the user pastes.
- **Listing tools.** `tools/list` (with pagination) when a server is enabled, and again at the
  start of each new chat. Kept per server: name, description, input schema, and the
  annotations `readOnlyHint`, `destructiveHint`, `openWorldHint`.
- **Calling.** `tools/call` with a 120 s limit (configurable), cancelled by the run's cancel flag
  (the same `Arc<AtomicBool>` the model request uses). Results: text content kept, images
  passed on as `ToolOutput::Image`, other content summarised as "[resource: …]".

### Where the tools go in the request

The system prompt and tool list must stay identical within a conversation (prompt caching on
Anthropic, encrypted reasoning on OpenAI; see `anthropic.rs` and `openai.rs`). So:

- `Chat` gains `tools: Vec<ToolSpec>`, fixed when the chat starts (`new_chat` in
  `agent_run.rs`): the browser's tools plus every enabled server's enabled tools.
  `send_request` builds the body from `chat.tools` instead of calling
  `actions::anthropic_tools()` / `openai_tools()` directly.
- **OpenAI / ChatGPT:** each server is its own namespace (`{"type":"namespace","name":
  "mcp_linear", …}`), next to `web_browser`. Namespace names are checked against a reserved
  list; we already learned `browser` is reserved, so names are always prefixed `mcp_` and the
  live test (below) covers new ones. Calls come back with the plain tool name; the namespace
  field (or, if absent, a name lookup across servers) picks the server.
- **Anthropic:** flat names `mcp_<server>__<tool>`, cut to Anthropic's 64-character limit with
  a short hash on collision. Not `strict`: the browser's tools already exceed Anthropic's
  20-strict-tool and 24-optional-parameter limits.
- **Schemas** are passed through after cleaning: drop keywords the provider rejects, force
  `additionalProperties: false` only where the schema already lists every property. Input is
  checked against the schema in Rust before calling (as `actions::validate` does for ours).
- **Limits.** A chat carries at most 80 MCP tools. Past that, the panel says "Too many tools
  (113). Turn some off in Tools and connections." and the extras are left out, by server order.
  *Later:* Anthropic tool search / deferred tools would lift this.

### Running a call

`tools::start_call` currently rejects any name `actions::find` doesn't know. It becomes: browser
action → as today; otherwise look the name up in `chat.tools` → `Act::Mcp { server, tool,
input }`, which spawns the call on a worker and finishes through `on_worker`
(`WorkerEvent::McpResult { run, call_id, result }`). Step text: "<Server> · <tool title or
name>".

Results are fenced the same way pages are (`agent::page_block`), labelled
`<tool-result server="linear">`, and the system prompt line about page content extends to
"anything from a page or a connected tool".

### Rules (`src/agent/policy.rs`)

New `check_mcp(server, tool, annotations, grants) -> Decision`:

| Tool says | Decision |
|---|---|
| `readOnlyHint: true` | Run |
| `destructiveHint: true` | Ask every time (`Approval::McpDestructive`) |
| anything else (writes, or no annotations) | Ask once per server per chat (`Approval::McpServer`), then Run |

Annotations are hints from the server, so they are only trusted to relax a rule when the user
said so: a server added by the user is trusted for `readOnlyHint` by default, with a setting per
server "Ask before every tool" for servers they're unsure of. Site permissions (10) add a
per-server Off / Ask / Allow that overrides this table.

### macOS

Same code. Local servers run with the user's login environment: `PATH` from a login shell is
read once (`/bin/zsh -lc 'echo $PATH'`), since apps started from Finder don't get it.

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

## Testing

- Unit: config round trip with no secrets in `agent.json`; name mapping both ways (namespace
  and flat, long names, collisions); schema cleaning; the `check_mcp` table; a chat's tool list
  doesn't change when servers change mid-chat.
- A fake MCP server in `tests/fixtures/mcp/` (a small Node script over stdio, and the same over
  HTTP on 127.0.0.1) with a read-only tool, a writing tool and a destructive one; Rust tests
  drive the client against it.
- Live (`src/agent/live.rs`, ignored): a ChatGPT and an Anthropic conversation with the fake
  server's tools added, checking the provider accepts the namespaces and names and the call
  round trips.

## Open questions

- Which reserved namespace names exist on the ChatGPT backend besides `browser`? Only a live
  request tells; keep the `mcp_` prefix until known.
- Should read-only tools from a newly added server ask once anyway, until the user has seen
  the server work?
- Do we want an "Allow always" for a server's write tools, across chats? Aside has it for its
  vault; it trades safety for fewer questions.
