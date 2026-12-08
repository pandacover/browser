# 06. Long tasks

Status: Built (see "As built" at the end) · Phase 1 · Size M · Depends on: none

## Problem

A task that takes more than a few dozen actions fails in three ways.

1. **The step limit.** `next_call` in `src/browser/agent_run.rs` counts every tool call against
   `MAX_STEPS` = 60 per message. At 61 it closes the open calls with "Not run: the step limit
   for one message was reached…" and shows "Stopped after 60 steps. Send a message to keep
   going." Sorting a few hundred emails, or filling a long form across pages, stops halfway
   even when every step was useful.
2. **The context fills up.** Every request resends the whole `Chat::history`:
   - each `read_page` result, up to about 25–30k characters
   - each screenshot as base64.

   Nothing is ever dropped. A 60-step task with 20 reads is around 150k tokens per request, so
   it gets slow and expensive and finally hits the model's window. The only way out is a new
   chat, which forgets the task.
3. **Nothing survives a restart.** Chats live in memory only: `AgentUi::chat` plus up to
   `MAX_PAST_CHATS` = 20 in `past`. `session::save_agent` writes settings to `agent.json` but no
   conversations. Closing the browser mid-task loses the task and its history.

Both providers have rules about replaying history:

- **Anthropic** thinking blocks must go back unchanged, and editing older content on the
  client side breaks the binding of later thinking blocks.
- **OpenAI** reasoning comes back as `encrypted_content` (`include:
  ["reasoning.encrypted_content"]` in `openai::body`) and is replayed as is.

Any trimming has to respect both.

## What others do

- **Aside** says long tasks "use about half as many tokens" after a change (changelog, Oct 21),
  and that tasks run for hours in the background (docs). Company claims only; the method isn't
  described.
- **Comet:** reviewers report tasks stalling or giving up partway through long lists (DataCamp,
  MakeUseOf). No documented limits.
- **Anthropic API** (checked in the claude-api skill's docs, not from memory):
  - Context editing, beta `context-management-2025-06-27`: `context_management.edits` with
    `clear_tool_uses_20250919` (optionally `clear_tool_inputs: true`) clears old tool results
    on the server.
  - Server-side compaction, beta `compact-2026-01-12`: edit `{"type": "compact_20260112"}`,
    default trigger 150k input tokens. It returns a `compaction` block that must be sent back in
    the assistant turn. The docs list it for Opus 5.5, and say Sonnet 5.5 and Haiku 5.5 carry
    threshold compaction over.
  - Server-side edits don't count as client edits for preserved thinking. Client-side pruning
    of old tool results does break later thinking blocks, unless
    `thinking.block_binding.prefix_mismatch_behavior: "drop_block"` is set (beta
    `thinking-binding-controls-2026-08-01`).
  - Any edit rewrites the cache from that point, so trigger rarely and clear in chunks
    (`clear_at_least`).

## Goal

- A task can run for hundreds of steps, with the user checking in now and then instead of
  restarting.
- Requests stay well under the window and stay cache-friendly.
- Chats survive a restart, and an interrupted task can be continued with one click.
- Provider replay rules are never broken.

## Non-goals

- Running tasks while the panel is closed or in other tabs at once (08).
- Remembering facts across chats (17).

## What the user sees

- **Check-in:** instead of "Stopped after 60 steps", at 100 weighted steps (and every 100
  after) the panel asks:

```
Still working: 100 steps so far, about 40 emails labelled.
[Keep going]  [Stop here]
```

  The second line is the model's own last progress note. **Keep going** grants another 100.
  The dock shows the same question.
- **Hard stop:** at 400 steps, or when the same call returns the same result 3 times in a row:
  "Stopped: this was going in circles. Send a message to steer it." (or "…reached 400 steps").
- **Compaction:** nothing, except one notice row: "Older steps were summarized to make room."
- **After a restart:** the panel's chat menu lists saved chats, and the last one reopens as it
  was. A task the browser closed in the middle shows "Stopped: the browser closed." with
  **Continue**. Nothing restarts on its own.
- **The chat menu** (there is no Settings page yet): "Keep chats" (7 days, 30 days, Forever,
  Don't keep; 30 days by default) and **Delete all chats…** (asks first). Each chat in the menu
  has **Delete**, and the open one has **Delete this chat**.

## Design

### Budget instead of a step limit

```rust
struct Budget { used: u32, granted: u32, last: Option<(String, u64)>, repeats: u8 }
const CHECK_IN: u32 = 100;
const HARD_CAP: u32 = 400;
```

- It replaces `steps` and `MAX_STEPS` in `AgentUi`.
- Weights: read-only calls (`read_page`, `find`, `read_list`, `get_browser_state`) count 1, and
  so do page actions. A batch (03) counts `1 + steps / 10`.
- `last` is the hash of the call name, its input and its result text. Three identical calls in
  a row end the task.
- When `used >= granted`, `next_call` doesn't close the calls. It parks the queue and sets an
  ask: a new `Approval::CheckIn { used, note }`, using the existing `ask` machinery, so Esc and
  Stop behave the same. **Keep going** adds `CHECK_IN` to `granted`. **Stop here** closes the
  calls with "Not run: the user stopped here. Tell them what's done so far.", which gets a final
  summary turn, as today.

### Keeping the context small

Each provider has its own path, chosen in the provider modules. `Chat::history` itself is never
edited: it stays the full record (for persistence and the panel).

**Anthropic** (`src/agent/anthropic.rs`): server-side only, so thinking stays valid.

- `body` adds:

```json
"context_management": { "edits": [
  { "type": "clear_tool_uses_20250919",
    "trigger": { "type": "input_tokens", "value": 100000 },
    "keep": { "type": "tool_uses", "value": 6 },
    "clear_at_least": { "type": "input_tokens", "value": 30000 },
    "exclude_tools": ["get_browser_state"] },
  { "type": "compact_20260112" } ] }
```

- `headers` adds `context-management-2025-06-27` and `compact-2026-01-12` to the betas.
- The field is the same on every request of a chat, like `system` and `tools`.
- The exact field names (`trigger`, `keep`, `clear_at_least`, `exclude_tools`) are checked
  against the API reference before coding, and a live test confirms each model accepts both
  edits. If one isn't accepted, drop it for that model rather than editing client-side.
- A `compaction` block arrives inside the assistant turn's raw content. `Item::Assistant` keeps
  raw content unchanged already, so it's replayed with no extra work. The stream parser must
  pass the block through (and the panel ignores it). After one appears, the panel adds the
  "summarised" notice.

**OpenAI and ChatGPT** (`src/agent/openai.rs`): the ChatGPT route rejects `truncation`, so
elision is client-side, done in `input()` while building the request.

- A result's kind comes from its call's tool name, read from the assistant turn before it
  (`tool_use` / `function_call`), not a new field on `ToolResult`: it works the same for a chat
  loaded from disk, and no constructor changes. Reads are `read_page`, `read_list` and `find`;
  a screenshot is any image result.
- When the history's estimated size (characters / 4, a screenshot as 1,600 tokens) passes 80k
  tokens, old results are replaced (`src/agent/trim.rs`):
  - every `Read` result except the last 3 becomes "[Read of “Inbox” — removed to save space.
    Read again if you need it.]"
  - every `Shot` except the last 2 becomes "[Screenshot removed.]".
- `function_call` and `function_call_output` pairs, `call_id`s, and reasoning items are kept
  exactly. Only the output text changes.
- Elision is cut in steps of 20k tokens, not per request, so the prefix stays stable for the
  cache between steps.
- A live test confirms the route accepts replayed `encrypted_content` after earlier outputs
  change. If it doesn't, the fallback is to drop old reasoning items rather than fail the task.

**Anthropic fallback**, if server-side editing turns out unavailable on a model: client-side
elision as above, plus `thinking.block_binding.prefix_mismatch_behavior: "drop_block"` (beta
`thinking-binding-controls-2026-08-01`), so mismatched thinking is dropped instead of rejected.

### Saving chats

Files, under `user_data_dir()`:

```
chats/index.json                    [{ id, title, provider, model, updated, rows: n }]
chats/<id>.json                     one chat
chats/<id>/shot-<call_id>.jpg       screenshots, referenced by file name
```

- `Chat`, `Item`, `ToolResult` and `Row` get `to_json`/`from_json`, hand-written like
  `Settings`.
- `Item::Assistant` is stored as the raw provider `Value`, byte for byte, including thinking
  signatures, compaction blocks and `encrypted_content`. Without them a resumed chat would be
  rejected.
- `ToolOutput::Image` stores the file name instead of base64.
- Chat ids become random 64-bit values so they don't collide across restarts (`next_chat` is a
  counter today).
- Writes go through `write_atomic`, debounced to one per 2 s while running, and right away on
  `finish_run` and on exit.
- At startup, chats older than the retention setting are deleted. "Don't keep" writes nothing
  and deletes the folder.
- The chat menu still shows the 20 most recent (`MAX_PAST_CHATS`), with **More…** for the rest.

**Never stored:** API keys, OAuth tokens, or anything else from
`agent::creds`. Requests are built at send time and headers are never saved. A test greps a
saved chat for the key used in that test.

### Resuming

On load, a chat whose last item is an assistant turn with `open_calls` gets
`close_calls("The browser was closed before this ran.")`, so the history is valid for both
providers, plus the row "Stopped: the browser closed."

**Continue** sends a user item "Continue the task. The browser was restarted: tab ids and
element refs from before are gone; check the tabs first." Tab ids don't survive a restart, so
the model must look again. Grants (`grants.sites` persist already; `seen` and `user_hosts`
don't) start empty, as for a new chat.

### macOS

Nothing differs. Screenshots don't exist there, so no `Shot` results.

## As built

- **Anthropic fields** were checked against the live docs (context editing, threshold
  compaction): `trigger`, `keep`, `clear_at_least` and `exclude_tools` exist as written, both
  edits and betas are documented for Opus 5.5, Sonnet 5.5 and Haiku 5.5, and a compaction block
  streams as `content_block_start` plus one `compaction_delta` (handled in the assembler). The
  docs don't say whether the two edits may go in one request, and no Anthropic key was
  available to try it live. So if a request comes back 400 naming context management, that chat
  switches to the fallback for good (`Chat::trim_here`, saved with it): trimming here plus
  `thinking.block_binding.prefix_mismatch_behavior: "drop_block"` with its beta, chosen by the
  body in `anthropic::headers`. A `compaction` stop reason carries on like `pause_turn`.
- **Interrupted tasks:** a chat is saved with `running: true` while a task runs, so a task the
  browser closed on during a request (not only one with open calls) gets "Stopped: the browser
  closed." with **Continue** (a `resume` row). Continue shows "Continue" as the user's message
  and keeps the chat's own model; if the provider was changed since, it says to switch back.
- **Check-in** is `Approval::CheckIn { used, note }` on the ask card: "Still working: 100 steps
  so far." with the model's last line before its calls as the second line, **Keep going** /
  **Stop here** (Esc). Hard stops: "Stopped: this reached 400 steps. Send a message to steer
  it." and "Stopped: this was going in circles. Send a message to steer it."
- **Chat ids** are random and below 2^53, so the panel's JavaScript reads them exactly. Rows get
  fresh ids when a chat is read from disk.
- **Live:** `live_chatgpt_long_conversation` trims a small two-read conversation (from 2k tokens
  instead of 80k, to keep requests small) and checks every listed ChatGPT model accepts it, then
  that a saved and reloaded chat continues. `live_anthropic_long_conversation` does the same on
  Anthropic (server-side edits on every turn, the fallback on the last) and is skipped without a
  key.

## Safety

- Saved chats hold page content (email subjects, document text), so they're as private as
  history. They live in the user data folder, follow the retention setting, and **Delete**
  removes the files, not just the index entry.
- The check-in is an ask, so the user always gets a natural stop point on long runs. A budget
  increase only ever comes from the user's click.
- Policy state isn't restored from a chat: no "already approved" ask carries over a restart.

## Testing

- Unit:
  - budget weights, check-in at 100, the hard cap, and loop detection
  - OpenAI elision: which results go, pairs and reasoning untouched, stepwise cut points
  - Anthropic `body` has `context_management` identically on every request of a chat
  - chat JSON round trip, including raw thinking and compaction blocks
  - screenshots written as files
  - `close_calls` on load
  - retention purge
  - no key in saved chats.
- Live (`src/agent/live.rs`, saved creds):
  - each Anthropic model accepts the `context_management` body and betas
  - a scripted 150k-token history triggers clearing or compaction, and the next turn with
    thinking succeeds
  - ChatGPT accepts a history with elided outputs and replayed `encrypted_content`
  - a saved and reloaded chat continues on each provider.

## Open questions

- The defaults: are 100 steps per check-in and a 400 cap right? Measure them on the Gmail
  labelling task once 03 lands; with batches it may need far fewer.
- Should compaction keep the site note (05) and the user's first message verbatim? Anthropic's
  compaction decides on the server. On OpenAI, the first user item is never elided.
