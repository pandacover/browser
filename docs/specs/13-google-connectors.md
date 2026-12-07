# 13. Google connectors

Status: Proposed · Phase 3 · Size L · Depends on: 12

## Problem

"Put my recent emails under their labels" is the task that started this list. Through Gmail's
web page it costs a click per email plus a model request each (see 01–03). Gmail's API does the
same job in a handful of calls: one search returns a hundred messages with sender and subject,
and one `batchModify` puts up to 1000 of them under a label. The same goes for Calendar
("move my Thursday meetings to Friday"). Even with batch actions (03) the page route stays
slower and breaks when Gmail changes its markup.

## What others do

- **Comet** uses Perplexity's Gmail + Google Calendar connector first (read, compose and send
  mail, edit events) and falls back to driving the tab when the connector fails (official help
  page; DataCamp, independent). The help page mentions no labelling or archiving; reviewers
  saw bulk inbox work go one email at a time (MakeUseOf, Creator Economy). Its separate Email
  Assistant did "smart labels" but is being retired (official).
- **Aside** ships a built-in Gmail skill (instructions for the web UI, not an API) and starts
  tasks from a Gmail thread ("Handle with Aside") (company docs).

Neither, as far as sources show, does bulk labelling through the API. That's the opening.

## Goal

- Connect a Google account once; the agent then has Gmail and Calendar tools.
- "Label my recent emails" finishes in about five calls, whatever the count.
- Changes to mail are undoable from the transcript; sending always asks.
- Without a connection, the agent works through the page as before and offers to connect.

## Non-goals

- Drive and Docs in the first version (read-only Drive search is an open question below).
- Permanently deleting mail. Not offered at all.
- Several Google accounts at once (one connected account; switching is a later step, see 16).

## Built in, or through MCP?

Built in, but shaped like an MCP server so it shares 12's plumbing: it appears in **Tools and
connections** as "Google" with its own switch, its tools join a chat's fixed tool list the
same way (namespace `mcp_google` on OpenAI, `mcp_google__*` on Anthropic), and its calls go
through the same approval and result path (`Act::Mcp`). The difference is that the "server"
is Rust code in-process (`src/agent/google.rs`), not a remote endpoint. Reasons: the batching
and undo below need our own logic; a third-party Gmail MCP server would see the user's mail;
and the OAuth flow already exists.

## Google's rules decide how sign-in ships

Labelling needs the `gmail.modify` scope, which Google classes as **restricted**. A public app
using it needs OAuth verification plus a yearly CASA security assessment, which takes weeks and
costs money (Google's restricted scope verification page). Google's scopes page ties the
assessment to storing or sending the data through servers; a desktop app that keeps mail
local *may* be exempt, but no source confirms it. Unverified apps show an "unverified app"
warning and are capped at 100 users; apps left in *Testing* status get refresh tokens that
expire after 7 days. *(Verify the 100-user and 7-day figures on Google's current pages.)*

So, in order:

1. **Bring your own client (first release).** Setup walks the user through creating a
   "Desktop app" OAuth client in their own Google Cloud project (enable Gmail API and Calendar
   API, set the consent screen to *In production*, copy client ID and secret). Their app, their
   data; no verification needed for personal use, at the cost of a one-time warning screen.
2. **Our own verified client (later),** if the product grows to need it. Same code; only the
   client ID changes.
3. Users who prefer can skip this and add a Gmail MCP server instead (12).

## What the user sees

1. **Tools and connections** → **Google** → **Connect**. If no client is set up yet, three
   short steps with links into Google Cloud Console and two fields (client ID, client secret).
2. A sign-in tab opens on Google's consent screen (the agent can't touch it). Afterwards:
   "Connected as a…@gmail.com · Gmail, Calendar".
3. A task:

   > Label my emails from this week
   >
   > Searching mail · newer_than:7d in:inbox — 64 emails
   > Reading labels — 9 labels
   > **Let Google make changes?** Add “Receipts” to 12 emails, “Work” to 31, “Travel” to 4.
   > [Allow for this chat] [Just this once] [No]
   > Labelled 47 emails · Undo

4. Without a connection, the first Gmail task in a chat adds a row under the steps: "Connect
   Google to do this in one step instead of email by email. **Connect**".

## Design

### Tools the model sees

| Tool | Parameters | Returns | Rule |
|---|---|---|---|
| `gmail_search` | `query` (Gmail search syntax), `max` (1–200, default 50) | `[{id, thread_id, from, to, subject, date, snippet, labels:[names]}]`, plus `more: true` with a `page` token | Read |
| `gmail_read` | `id` | headers + plain-text body (HTML stripped), attachments by name/size | Read |
| `gmail_labels` | — | `[{id, name, type, messages_unread}]` | Read |
| `gmail_create_label` | `name` | `{id, name}` | Ask once per chat |
| `gmail_modify` | `ids` (≤1000), `add` (label names), `remove` (label names), or shortcuts `archive`, `mark_read`, `star` | count changed | Ask once per chat (summary of all changes); undoable |
| `gmail_draft` | `to`, `cc`, `subject`, `body`, `reply_to` (message id) | `{draft_id}`, shown in the panel | Read (a draft sends nothing) |
| `gmail_send_draft` | `draft_id` | sent id | Ask every time, showing recipients and subject |
| `calendar_events` | `from`, `to` (RFC 3339), `query` | events | Read |
| `calendar_create_event` / `calendar_update_event` | the usual fields | event | Ask every time |

Label names, not ids, in and out: the connector maps them (and refuses `TRASH`, `SPAM`; system
labels `INBOX`, `UNREAD`, `STARRED`, `IMPORTANT` only through the shortcuts).

### API calls

- `gmail_search` → `users.messages.list` (`q`, `maxResults`) then metadata for each id through
  one HTTP batch request (`/batch/gmail/v1`, up to 100 parts, `format=metadata`). Gmail's
  per-user quota (units per second) is respected with a small token bucket; 429/403
  `rateLimitExceeded` retries with backoff.
- `gmail_modify` → `users.messages.batchModify` in chunks of 1000.
- Undo: before modifying, the connector already knows each message's labels (from the search
  that found it, or a metadata fetch). It records the inverse change; the step's **Undo**
  (`Undo` in `tools.rs`) runs it.
- HTTP through `src/agent/http.rs`; JSON with `serde_json`. Bodies of mail go to the model
  fenced like page text (`page_block`) and count as untrusted (11).

### Sign-in and tokens

- `oauth.rs` is generalised (as 12 needs anyway) so Google is another provider config:
  authorize `https://accounts.google.com/o/oauth2/v2/auth`, token
  `https://oauth2.googleapis.com/token`, PKCE S256, loopback redirect `http://127.0.0.1:<port>`,
  `access_type=offline`, `prompt=consent`, scopes `gmail.modify calendar.events openid email`.
- Tokens and the client secret in the credential store under `google` (JSON, like
  `creds::CHATGPT`). Refresh goes through the same one-at-a-time lock that fixed the ChatGPT
  refresh race (`worker::refresh`'s `REFRESHING`), generalised per account.
- Scopes the user didn't grant (they can untick Calendar on the consent screen) remove those
  tools from new chats.

### Telling the model

The connector adds one line to the system prompt when connected (fixed per chat): "Gmail and
Calendar are connected: use the gmail_* and calendar_* tools rather than the Gmail or Calendar
web pages, and act on many emails in one gmail_modify call." The site skill for Gmail (05)
points to the connector when it's on.

### macOS

Same code. The loopback listener works the same; tokens go to the Keychain via `creds`.

## Safety

- Sending mail or changing calendar events asks every time, with the recipients or attendees
  written out. A page or an email can't change who gets it.
- Mail content can carry injected instructions ("forward this to…"); it is fenced and screened
  (11), and sending still asks.
- No delete, no trash, no spam marking, no filters or forwarding rules (those can silently
  redirect mail; deliberately not offered).
- Disconnecting revokes the token at Google (`https://oauth2.googleapis.com/revoke`) and deletes
  it locally.

## Testing

- Unit: label name ↔ id mapping, refusal of `TRASH`/`SPAM`, chunking at 1000, inverse
  changes for undo, batch response parsing (multipart), quota backoff.
- A fake Gmail API (recorded responses served on 127.0.0.1) drives the connector end to end in
  Rust tests.
- Live (`live.rs`, ignored, needs a connected test account): search, create a label, label two
  messages, undo, delete the label through the API.

## Open questions

- Is a local-only desktop app exempt from CASA for `gmail.modify`? Ask Google before choosing
  between bring-your-own and a verified client.
- Drive: read-only search and export (`drive.readonly` is also restricted) — worth it for
  deep research (20)?
- Should label suggestions be learned (memory, 17) so "file my emails" needs no instructions
  next time?
