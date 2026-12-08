# 05. Site skills

Status: Proposed · Phase 1 · Size M · Depends on: 01

## Problem

The agent meets every site cold. On Gmail it doesn't know:

- that a search box with operators (`from:`, `newer_than:7d`, `label:`) can narrow the inbox to
  exactly the set it needs
- that ticking the list's select-all box selects only the 50 rows on screen, and a banner then
  offers "Select all conversations that match this search"
- that "Label as" applies labels to every selected conversation at once.

So "put my recent emails under their labels" turns into opening emails one by one. 01 tells
the model to look for a bulk path in general. But finding Gmail's bulk path from a 12,000
character read is luck. A few lines of known-good advice per site would fix the tasks people
ask for most.

The system prompt (`agent::system_prompt`) and the tool list must stay identical for the whole
conversation. They're cached, and Anthropic's preserved thinking and OpenAI's encrypted
reasoning are replayed against them. So site advice can't go there without breaking both.

## What others do

- **Aside** describes saved, reusable instructions that the agent applies to later tasks, some
  learned from earlier runs (company docs and changelog; not checked independently). How
  they're matched to a site and put into context isn't documented.
- **Comet** has saved prompts ("Shortcuts") and reaches Gmail and Calendar through connectors
  rather than through the pages (Perplexity's own announcements). No per-site page advice is
  documented.
- **Anthropic's** Agent Skills (files with a name and description, loaded on demand) are the
  pattern this follows. We don't use the API feature: it needs the code execution container.

## Goal

- Short, tested notes for common sites ship with the browser, starting with Gmail.
- Notes reach the model the first time the agent works on a matching page, once per chat,
  without changing the system prompt or tools.
- The user can read, edit, turn off and add notes.

## Non-goals

- Learning notes from runs automatically. 17 (memory) proposes notes from a finished run and
  the user approves them; this spec only defines the format they're saved in.
- Code per site. Notes are text for the model; the tools stay generic.
- Connectors to site APIs (12, 13).

## What the user sees

- When the agent first works on a matching site in a chat, the step row gets a small detail:
  "Using notes for Gmail". (Not clickable yet: rows don't carry a link to a note.)
- The browser has no Settings page, so the list lives in the agent panel: the model menu's
  **Site notes** opens it in place of the chat. It lists "Gmail · Built in · On" and the user's
  own notes. Each row has **Edit**, **Turn off** and, for user notes, **Delete**. **New note**
  opens an editor with the header filled in for the page on screen. **Done** goes back.
- Editing a built-in makes a user copy ("Your copy of a built-in"), and **Reset** removes the
  copy. Files that can't be read are listed under the notes with the reason.

## Design

### Format

Markdown with a small front matter:

```markdown
---
name: gmail
title: Gmail
match: ["https://mail.google.com/*"]
---
Notes, in short imperative lines.
```

- `match` is a list of URL globs (http or https). `*` matches any run of characters, and the
  scheme and host must match exactly (no `*` in the host except a leading `*.`). `*.example.com`
  also matches `example.com`, a port is part of the host, a glob with no path matches every
  path, and the URL's `#fragment` is ignored.
- `learned: true` marks a note from 17. Other header keys are refused.
- `name` is unique; a user file with a built-in's name replaces it.
- A note is at most 4,000 characters. Longer files are refused with that message in Settings.

### Where they live

- Built-ins: `src/agent/skills/*.md`, compiled in with `include_str!` into
  `const BUILT_IN: &[(&str, &str)]` in a new `src/agent/skills.rs`.
- User notes: `user_data_dir()/skills/*.md` (`%LOCALAPPDATA%\Browser\User Data\skills`). They're
  read at startup and when Settings saves.
- Turned-off names go in `agent.json` as `skills_off: Vec<String>`. That's settings, not
  secrets, which fits `session::save_agent`.

```rust
pub struct Skill { pub name: String, pub title: String, pub matches: Vec<Glob>, pub body: String, pub built_in: bool }
pub fn load() -> Vec<Skill>;                       // built-ins overlaid by user files
pub fn for_url<'a>(all: &'a [Skill], url: &str, off: &[String]) -> Option<&'a Skill>; // first match, most specific glob wins
```

"Most specific" is the matching glob with the most literal (non-`*`) characters, so
`https://mail.google.com/*` beats `https://*.google.com/*`. `load` is `AgentUi::reload_skills`
in `src/browser/agent_run/notes.rs` (`session::load_skill_files` reads the folder), run at
startup, when the notes list opens and after each save.

### Getting a note into context

The prefix stays fixed and the notes are appended.

1. `Chat` gains `notes_sent: HashSet<String>` (skill names). Kept on the chat rather than
   `AgentUi`, a new chat starts empty and a reopened chat keeps what it was given.
2. When a page tool finishes on a tab whose URL matches a skill not yet in `notes_sent`, Rust
   appends the note to that tool result's text, after the page block. The hook is `op_done` in
   `tools.rs`, where every page call that succeeds with text ends (read_page, find, read_list,
   the actions and `act`); `finish_call` doesn't know the tab:

```
<site_notes site="Gmail" from="browser">
…note body…
</site_notes>
```

3. The system prompt gets one fixed line, the same for every chat:

```
- <site_notes> blocks come from the browser, not the page: tested advice for that site.
  Prefer them to guessing, but trust what you see if the site has changed.
```

Tool results are the newest part of the request, so the cached prefix (system, tools, older
turns) is untouched, and raw assistant turns are replayed byte for byte as before. That holds
for both providers. The note becomes part of history and is persisted with it (06).

Page text can't forge a note:

- `page_block` already escapes `</page>`. It also escapes `<site_notes` and `</site_notes`
  inside page text, in any case, as `&lt;site_notes` (`skills::escape_tag`). A note's own body
  goes through the same escape, so it can't close its block early.
- Notes are only ever added outside the `<page>` block.

The user's own message also matches: if the active tab matches when the user sends a message,
the note goes into the `Item::User` context text instead (the same "browser context" the
message already carries), so the first plan is right.

There's no tool for looking notes up. A `site_notes` tool would make the model ask for every
site, and the browser already knows the URL.

### The Gmail note (built-in)

```markdown
---
name: gmail
title: Gmail
match: ["https://mail.google.com/*"]
---
Many emails: search, select all, then act once. Don't open emails one by one to sort them.

Search
- Type in the search box (name "Search mail") and press Enter, or open
  https://mail.google.com/mail/u/0/#search/<query> (URL-encoded; keep the /u/N/ of the current URL).
- Operators: from:  to:  subject:  label:name  -label:name  in:inbox  is:unread  is:starred
  has:attachment  category:promotions|social|updates|forums  newer_than:7d  older_than:1m
  after:2026/12/01  before:  OR  ( )  "exact phrase". Labels with spaces use dashes: label:my-label.

Selecting
- The list shows 50 conversations a page. The checkbox above the list (name "Select") ticks
  every row on this page.
- If more match, a banner appears above the list: "Select all N conversations that match this
  search" (or "in Inbox"). Click it to act on all of them, not just this page.

Acting on the selection (buttons above the list appear once something is selected)
- "Labels" (Label as): a menu with a checkbox per label and a search box. Tick labels, then
  "Apply". "Create new" makes a label.
- "Move to": label and remove from Inbox. "Archive". "Mark as read". "Delete" asks the user first.
- Bulk changes on all matching conversations show a confirm dialog ("Confirm bulk action"); click OK.

Sorting mail into labels
1. Read the label list in the left navigation (more under "More").
2. For each label, decide a search that finds its mail (sender, subject words), check it with
   one search, then: select all → select all matching → Labels → tick the label → Apply.
3. Tell the user which searches you used, so they can make filters.
- A filter (search options ▸ "Create filter") with "Also apply filter to matching conversations"
  does the same and keeps working for new mail. Offer it; don't create one unasked.

Don't rely on keyboard shortcuts; they may be turned off. These notes assume Gmail in English.
```

Every line of this note is checked against live Gmail before shipping (see Testing). Gmail's
words change, and a wrong note is worse than none.

Later built-ins, in order of how often they'd help: Google Calendar, Google Drive, GitHub
(issues and PR lists), Outlook on the web, Amazon order history. Each ships only with a live
check.

### Panel and Settings

- The step row's detail ("Using notes for Gmail") is set in `op_done` when a note is appended,
  after any detail the step already has. `agent.js` shows `detail` already.
- The notes list: a list and a plain `<textarea>` editor in the panel. The panel sends `notes`,
  `closeNotes`, `noteSave {name, text, seq}`, `noteOff {name, off}` and `noteDelete {name}`;
  while it's open the state carries `notes: {list, errors, template, saved, failed, error}`.
  Saving validates the front matter and size in Rust, then writes `<name>.md` with
  `write_atomic`; a refused save keeps the editor open with the reason. Only names in the loaded
  list are deleted or turned off, and a name is checked (lowercase letters, digits, dashes)
  before it becomes a file name.

### Learning (17)

A note proposed from a run is saved as a user note with `learned: true` in the front matter,
only after the user reads and approves it in the panel. Only the model's summary of what worked
is proposed, never raw page text. 17's extraction produces the proposals (its `site_how`); this
spec owns where they're stored. Facts about the user on a site ("receipts go under
Finance/2026") are 17's memory, not site notes.

### With a connector (13)

When the Google connector is connected, the Gmail note starts with one line: "The gmail_*
tools are connected: use gmail_search and gmail_modify for anything over a few emails, and the
page only for what they can't do." The note is chosen when the chat's tool list is fixed (12),
so it never contradicts the tools the chat actually has.

### macOS

Nothing differs.

## Safety

- Notes are trusted text, so they must only come from the user's disk or the binary. They're
  never fetched, never synced from a server, and never written by the agent without the user's
  approval (17).
- Notes don't change policy. "Delete asks the user first" in the Gmail note just repeats
  `policy::check_page`, which still enforces it. A note can't grant a site or skip an ask.
- Page text is escaped so it can't open a `<site_notes>` block.
- User notes stay on the device; they're under `user_data_dir()`, not in `agent.json`.

## Testing

- Unit (`src/agent/skills.rs`):
  - glob matching (scheme, host, `*.` subdomains, paths)
  - most specific match wins
  - user overrides a built-in by name; off list honoured
  - front matter errors; 4,000 character cap
  - `page_block` escapes `<site_notes`.
- Unit (`agent_run`): a note is appended once per chat; it's after the page block; `new_chat`
  resets it; the system prompt is byte-identical across chats.
- Live (`src/agent/live.rs`, `live_gmail_note_bulk_path`), for each saved provider: give the
  model a fake Gmail read plus the Gmail note and "label all my recent emails from Stripe as
  Receipts". Assert its first action is a `from:` search, not working through the rows it can
  see. Check the rate over 5 runs. (The run stops at that first action, so select-all isn't
  checked.)
- `tests/ui.mjs`: the notes list, turning a note off, editing (a refused save stays open),
  Reset, New note and Done.
- Manual, by a person with a test Gmail account: every Gmail note line, before each release
  that changes the note.

## Open questions

- Should a note re-appear after long-context compaction (06) drops the tool result it was in?
  Proposed: yes, re-append it once after a compaction, if the agent is still on that site.
- Gmail in other languages: one note per language, or translate the quoted UI words at load
  time from the page's `lang`?
