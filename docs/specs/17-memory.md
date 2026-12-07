# 17. Memory

Status: Proposed · Phase 4 · Size M · Depends on: 06

## Problem

Every conversation starts from nothing. The agent doesn't know that the user prefers aisle
seats, calls the "Work" space "the office", or that last week it learned how to file receipts
in this user's Gmail. `Settings` in `src/agent/mod.rs` keeps only setup (provider, models,
effort, allowed sites, host id); `AgentUi::past` in `src/browser/agent_run.rs` keeps up to 20
past chats in memory only, and they are gone when the browser restarts (06 makes them persist,
but a chat log is not memory: it is too long to send and mostly noise). The user repeats the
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

New module `src/agent/memory.rs`: `Memory::load()`, `facts()`, `site_notes(host)`,
`apply(changes) -> Vec<Change>`, `undo(change_id)`, `forget_all()`, plus parsing that tolerates
hand edits (anything that isn't a bullet is kept as is and not sent).

### Getting it into context

The system prompt (`agent::system_prompt`) must stay identical for a whole conversation, or the
prompt cache and the model's saved reasoning break. So memory goes in the **first user
message** of a chat, built in `agent_start` beside the existing tab context:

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
no tools. Input: the task's user messages, the agent's final answer, the names of tools that
failed and their errors, and the current memory. Output, as JSON:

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

The panel gets the changes as a new row kind, `RowKind::Memory { changes }`, rendered as the
"Remembered: …" line with Undo (Undo reverts through `log.jsonl`).

### Panel

`ui/agent.js`: a `memory` view (like `setup`), entered from the chat menu. Messages to the host:
`memoryOpen`, `memoryEdit {file, index, text}`, `memoryDelete {file, index}`,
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

## Open questions

- Should site notes be shared with 05's built-in skills as suggested edits, so a correction
  learned for one user could improve the shipped skill? (Only with explicit consent.)
- Should the extractor run for routines (19)? Probably into the routine's own notes file.
- Retention: keep forever, or offer 30/90 days like Aside?
