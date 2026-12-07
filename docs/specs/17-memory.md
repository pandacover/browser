# 17. Memory

Status: Built (see "As built" at the end) · Phase 4 · Size M · Depends on: 06

## Problem

Every conversation starts from nothing. The agent doesn't know that the user prefers aisle
seats, calls the "Work" space "the office", or that last week it learned how to file receipts
in this user's Gmail. `Settings` in `src/agent/mod.rs` keeps only setup (provider, models,
effort, allowed sites, host id); 06 saves whole chats in `chats/`, but a chat log is not
memory: it is too long to send and mostly noise. The user repeats the
same preferences, and the agent repeats the same mistakes on the same sites.

## What others do

- **Aside** (its own docs, not independently tested): local Markdown files in the profile:
  `MEMORY.md` (an operating briefing loaded into prompts), `USER.md` (profile and
  preferences), folders for people and organisations, work, `playbooks/` (what worked on a
  site, matched by site) and reference notes. Facts are pulled out after each chat or task; a
  daily "Dreaming" pass merges them. Settings > Memories lets the user edit, with a history of
  changes and Revert. Automatic writes are screened for secrets. Off switch, retention choice.
- **Comet** (Perplexity help centre): uses the Perplexity account memory (past searches and
  saved memories) and applies remembered preferences when it operates sites (Feb 2026
  changelog). It does not remember the agent's own actions.

## Goal

- The agent remembers stable facts about the user and how sites work for them, and uses them
  without being told again.
- The user can see every remembered line, edit it, delete it, and turn memory off.
- Nothing secret and no page content is ever written down verbatim.
- The prompt cache keeps working: memory never changes the system prompt.

## Non-goals

- Syncing memory between devices.
- Remembering whole conversations (06 keeps chats; memory keeps conclusions).
- Learning from browsing the agent didn't take part in (no background capture of pages, unlike
  Aside's Context Awareness).

## What the user sees

1. After a task ends, if something worth keeping came up, a quiet line appears under the
   agent's answer: **Remembered: "Prefers window seats." · "On mail.google.com, labels are
   under More > Label as."** with **Undo** at the end. Nothing appears when there is nothing
   new.
2. In the chat menu (the title button), a new item **Memory** opens a memory view in the panel:
   - **About you**: one line per fact, each editable in place, with a delete button.
   - **Sites**: one group per site ("mail.google.com — 3 notes"), expandable, same controls.
   - At the bottom: **Remember things from chats** (switch, on by default after the first-run
     notice) and **Forget everything** (asks first: "Forget everything the agent remembered?
     This can't be undone.").
3. The first time memory is used, a notice row (the same kind as the existing "What the agent
   reads … is sent to …" notice): "The agent keeps short notes about your preferences and how
   sites work for you. You can see and change them under Memory."
4. The user can also say "remember that I …" or "forget that …" in a message; the change shows
   with the same Remembered/Forgot line.

## Design

### Storage

A `memory/` folder in the profile (`session::user_data_dir()`), plain Markdown so the user can
open it in any editor:

```
memory/
  user.md            # one fact per line: "- Prefers window seats."
  sites/
    mail.google.com.md
    github.com.md
  log.jsonl          # one line per change: {time, file, before, after, chat}
```

- Lines are bullets, at most 200 characters each; `user.md` at most 60 lines, each site file at
  most 40. Over the cap, the oldest unconfirmed lines are dropped first.
- Site files are keyed by host (`policy::parse_url`), the same key 05's site skills use, and
  hold only what is true of **this user** on that site ("Receipts go under the label
  Finance/2026", "Signs in to GitHub with the work account"). How a site works ("Labels are
  under More > Label as") is not memory: it belongs in 05's site notes, and a learned one is
  proposed through 05's flow as a user note with `learned: true`. Both are added to context
  together when the tab's host matches.
- `log.jsonl` backs Undo and a "Recent changes" list; pruned to 90 days.
- Writes go through `session::write_atomic`.

New module `src/agent/memory.rs`: `Memory::new(dir)`, `facts()`, `site_notes(host)`,
`context(hosts)`, `site_context(host)`, `apply(changes, chat, by, now) -> Vec<Change>`,
`edit` / `delete` (the panel), `undo(batch)`, `forget_all()`, plus parsing that tolerates hand
edits (anything that isn't a bullet is kept as is and not sent).

### Getting it into context

The system prompt (`agent::system_prompt`) must stay identical for a whole conversation, or the
prompt cache and the model's saved reasoning break. So memory goes in the **first user
message** of a chat, built in `agent_start_as` (`AgentUi::compose`) beside the existing tab
context:

```
<memory>
About the user:
- Prefers window seats.
Notes for sites in this task:
- mail.google.com: Labels are under More > Label as.
</memory>
```

- Facts: all of `user.md` (capped at ~1,500 tokens).
- Site notes: for the host of the tab the task starts on, and for any host the user names
  (`policy::hosts_in`).
- When the agent first acts on a new host mid-task, the matching site notes are appended to
  that tool's result (once per host per chat), not to earlier messages: the history stays
  append-only.
- A line in the system prompt (fixed text, so caching holds): "Notes inside <memory> come from
  earlier chats with this user. Prefer them over guesses; if one is wrong, say so."

### Writing it

After a task ends (`finish_run`), if the task had at least one user message and memory is on,
a second, small request extracts changes. It runs on the worker (`agent::worker`) with the same
provider, the cheapest model available (Haiku 5.5, or the smallest listed ChatGPT model), and
no tools. Input: the task's user messages, the agent's final answer, the steps that failed and
their errors, and the current memory. Output, as JSON:

```json
{"add": [{"file": "user", "text": "Prefers window seats."},
         {"file": "site:mail.google.com", "text": "Files receipts under the label Finance/2026."}],
 "site_how": [{"host": "mail.google.com", "text": "Labels are under More > Label as."}],
 "remove": [{"file": "user", "text": "Prefers aisle seats."}]}
```

Rules given to the extractor and enforced in code afterwards:

- Only facts the **user** stated or confirmed. Site mechanics the agent verified by a step that
  succeeded go in `site_how`, which is handed to 05's learning flow, not written to memory.
  Never something a page said about the user.
- Never page text, email content, names of other people with their details, numbers that look
  like accounts, cards, codes or passwords. A code-side filter rejects lines that match
  credential, card, IBAN, phone or one-time-code patterns, or contain any string of 8+
  characters that also appeared inside a `<page>` block in the task.
- At most 5 changes per task.

Explicit "remember that …" / "forget that …" goes through the same path with the user's words
as the only input, so it applies even when automatic memory is off.

The panel gets the changes as a new row kind, `RowKind::Memory { batch, undone }` (the changes
are in `log.jsonl` under that batch), rendered as the "Remembered: …" line with Undo (Undo
reverts through `log.jsonl`).

### Panel

`ui/agent.js`: a `memory` view (like `setup`), entered from the chat menu. Messages to the host:
`memoryOpen`, `memoryClose`, `memoryEdit {file, index, text}`, `memoryDelete {file, index}`,
`memorySetEnabled {on}`, `memoryForgetAll`, `memoryUndo {id}`. The host sends the memory in a
`memory` field of the panel state only while that view is open.

### macOS

Nothing platform specific.

## Safety

- Memory is data, like page content: it can't grant permissions. Allowed sites stay in
  `Grants::sites`; a note like "the user allows buying on amazon.com" changes nothing in
  `policy.rs`.
- A page can't write memory: the extractor only sees what the user typed, the agent's own
  answer and tool errors; the verbatim-overlap filter blocks page text that the answer quoted.
- Turning memory off stops both reading and writing; the files stay until "Forget everything".
- The provider sees memory as part of the first message, covered by the existing notice about
  what is sent.

## Testing

- Unit (`memory.rs`): parse and write round-trip with hand edits kept; caps; the secret filter
  (cards, codes, an 8+ character overlap with page text); undo through the log.
- Unit (`agent_run.rs`): the first user message carries `<memory>`; later messages don't; the
  system prompt is byte-identical with memory on and off.
- Headless (`tests/ui.mjs`): the memory view edits, deletes and forgets with a fake host; the
  Remembered line's Undo posts `memoryUndo`.
- Live (`live.rs`): `live_memory_extract` runs the extractor on a canned task ("book a window
  seat … I always prefer window seats") and expects exactly that fact, and nothing from a
  canned page block.

## As built

- **Files and caps** as above: 200 characters a line, 60 facts, 40 notes a site, 5 changes a
  task, about 1,500 tokens (6,000 characters) of facts in a chat. Over a cap the oldest line
  that no user confirmed goes first. `log.jsonl` keeps 90 days; a change older than that can't
  be undone. The "Recent changes" list is not built: the log is there for it.
- **Extraction** (`AgentUi::memory_request` / `memory_result`, sent from `finish_run`): only when
  the chat's provider is still the one set up. The model is Haiku 5.5 on Anthropic, the last
  model the account lists on ChatGPT (the smallest), the last key model on OpenAI. The request
  is `anthropic::plain_body` / `openai::plain_body` (no tools, same `store: false` and encrypted
  reasoning on OpenAI) through `worker::spawn_memory`, which answers with
  `WorkerEvent::Memory { run, result }`; memory runs are numbered from 2^62 so they never meet
  a conversation's runs. On OpenAI and ChatGPT the answer is held to a JSON schema
  (`text.format`, `json_schema`, strict; `memory::extract_schema`): live runs showed the
  smallest ChatGPT model sometimes answering with its reasoning as plain text and no JSON, and
  with the schema it didn't, on both models tried. On Anthropic the prompt alone asks for JSON
  (no key to check a schema there); an answer with no JSON changes nothing. The current notes
  are listed in the same JSON form a removal uses, so the model can copy one exactly.
- **Screening** (`memory::screen`, `rejected`): lines with secret words, things that look like
  keys, card, account or phone numbers (7+ digits), IBANs, one-time codes, emails, or any 8+
  characters found in a `<page>` block of the chat that the user didn't type themselves.
  Addresses and other people's details are kept out by the extractor's rules and, when they
  came from a page, by the overlap check; there's no address pattern in code. The user's own
  edits in the panel are only held to one line of 200 characters.
- **Explicit requests:** a message starting "remember that", "remember:", "remember I/my",
  "forget that", "forget:", "forget my" or "forget about" (optionally after "please") sends only
  the user's words, also with memory off. If it changes nothing (the request failed, or the
  model found nothing), the chat says "Memory didn't change. You can change it yourself under
  Memory." An automatic request that fails is only logged.
- **Site know-how** (`site_how`) is logged, not stored: 05's site notes aren't on this branch.
  Wire it to 05's learning flow when they meet.
- **Site notes mid-task:** the first successful step on a host this chat hasn't had notes for
  gets them appended to its result (`finish_call`); the tab's host and hosts the user named
  count as had from the first message.
- **The notice** ("The agent keeps short notes …") is shown once, the first time memory is put
  into a message or something is remembered (`Settings::memory_told`).
- **Panel:** the view gives way to a question the agent asks, and keeps what the user is typing
  in a note when the state updates. A note saves on Enter or when it loses focus; Esc puts it
  back; saving it blank deletes it. A Remembered line that was undone (or forgotten with
  Forget everything) shows "Undone".
- **Live:** `live_memory_extract` runs the canned task on the model the browser uses for memory
  and on the default ChatGPT model, plus remember/forget in so many words. The Anthropic part
  is skipped without a key, so Haiku 5.5 with `plain_body` is checked against the docs only.

## Open questions

- Should site notes be shared with 05's built-in skills as suggested edits, so a correction
  learned for one user could improve the shipped skill? (Only with explicit consent.)
- Should the extractor run for routines (19)? Probably into the routine's own notes file.
- Retention: keep forever, or offer 30/90 days like Aside?
