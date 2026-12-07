# 13. Google connectors

Status: Built · Phase 3 · Size L · Depends on: 12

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
through the same rules and result path (`start_mcp_call` / `run_mcp_call` in
`browser/agent_run/connections.rs`). The difference is that the "server" is Rust code
in-process (`src/agent/google/`: `mod.rs` for the account, tools and calls, `gmail.rs`,
`calendar.rs`, `api.rs` for requests, quota, retries and batches), not a remote endpoint. In
`agent.json` it's the first entry of `mcpServers` (`"kind": "google"`, id `google`), always
there, off until it's connected, and never removed. The MCP manager hands its listings, calls
and sign-in to it (`mcp::Kind::Google`). Reasons: the batching and undo below need our own
logic; a third-party Gmail MCP server would see the user's mail; and the OAuth flow already
exists.

## Google's rules decide how sign-in ships

Labelling needs the `gmail.modify` scope, which Google classes as **restricted**. A public app
using it needs OAuth verification plus a yearly CASA security assessment, which takes weeks and
costs money (Google's restricted scope verification page). Google's scopes page ties the
assessment to storing or sending the data through servers; a desktop app that keeps mail
local *may* be exempt, but no source confirms it. Unverified apps show an "unverified app"
warning and are capped at 100 *new* users after that warning; apps left in *Testing* status get
refresh tokens that expire after 7 days (both checked on Google's pages, December 2026).

So, in order:

1. **Bring your own client (built).** Setup walks the user through creating a "Desktop app"
   OAuth client in their own Google Cloud project (enable Gmail API and Calendar API, set the
   app to *In production* on Audience, create the client on Clients, copy client ID and
   secret). Their app, their data; no verification needed for personal use, at the cost of a
   one-time warning screen.
2. **Our own verified client (later),** if the product grows to need it. Same code; only the
   client ID changes (`google::client`).
3. Users who prefer can skip this and add a Gmail MCP server instead (12).

## What the user sees

1. **Tools and connections** → **Google** ("Gmail and Calendar · Not connected") →
   **Connect**. If no client is set up yet, three short steps with links into Google Cloud
   Console (Gmail API, Google Calendar API, Audience, Clients) and two fields (client ID,
   client secret, masked); its **Connect** saves them and goes straight on.
2. A sign-in tab opens on Google's consent page (the agent can't touch it). Afterwards Google
   is turned on: "Connected as a…@gmail.com · Gmail, Calendar". The row's ⋯ menu has
   Tools, Change OAuth client… and Disconnect; if Google ends the sign-in, the row says
   "Needs sign-in" with **Connect**.
3. A task:

   > Label my emails from this week
   >
   > Google · Searching mail — 64 emails
   > Google · Reading labels — 9 labels
   > **Let Google make changes?** Add “Receipts” to 12 emails
   > [Allow for this chat] [Just this once] [No]
   > Google · Changing emails — 12 emails changed · Undo

   Each `gmail_modify` call is one question (the first one; after "Allow for this chat" the
   rest run), and each changed step has its own Undo.

4. Without a connection, the first time in a chat the agent acts in Gmail's or Calendar's
   pages, a row says "Connect Google to do this in one step instead of email by email"
   (or "event by event") with **Connect**, which opens Tools and connections (and the setup,
   if there's no client yet).

## Design

### Tools the model sees

| Tool | Parameters | Returns | Rule |
|---|---|---|---|
| `gmail_search` | `query` (Gmail search syntax), `max` (1–200, default 50), `page` | `{emails: [{id, thread_id, from, to, subject, date, labels:[names], snippet}], more, page}`; snippets only when `max` ≤ 50 | Read |
| `gmail_read` | `id` | headers, labels, plain-text body (HTML stripped, at most 20,000 characters), attachments by name and size | Read |
| `gmail_labels` | — | `{labels: [names], gmail: ["INBOX", "UNREAD", "STARRED", "IMPORTANT"]}` | Read |
| `gmail_create_label` | `name` | `{name, created}` (an existing one isn't made again) | Ask once per chat |
| `gmail_modify` | `ids` (1–1000), `add` (label names), `remove` (label names), shortcuts `archive`, `mark_read`, `star`, `important` (`false` does the opposite) | what changed and how many | Ask once per chat; undoable |
| `gmail_draft` | `to`, `cc`, `subject`, `body`, `reply_to` (message id) | `{draft_id, to, cc, subject}` | Read (a draft sends nothing) |
| `gmail_send_draft` | `draft_id` | `{sent, id, thread_id}` | Ask every time, showing recipients and subject ("can't be undone") |
| `calendar_events` | `from`, `to` (RFC 3339), `query` | `{events: [{id, summary, start, end, location, organizer, attendees}], more}`, at most 250 | Read |
| `calendar_create_event` / `calendar_update_event` | `summary`, `start`, `end` (RFC 3339 or a day), `attendees`, `location`, `description`; update takes `id` and only what changes | the event | Ask every time, with the guests written out |

Label names, not ids, in and out: the connector maps them (case doesn't matter), makes labels
to add that don't exist yet, and refuses `TRASH`, `SPAM`, Gmail's other own labels (`SENT`,
`DRAFT`, `CATEGORY_*`, …), and `INBOX`, `UNREAD`, `STARRED`, `IMPORTANT` except through the
shortcuts. `gmail_labels` gives no ids or unread counts: `labels.list` doesn't carry counts,
and fetching each label for them costs a batch per call for little use.

Sending and calendar changes are limited to what the browser has seen, so the question can
always say who it reaches: `gmail_send_draft` takes only drafts written with `gmail_draft`
(and re-reads the draft's To, Cc and Bcc just before sending, refusing if they changed in
Gmail since), and `calendar_update_event` only events listed with `calendar_events` or made
with `calendar_create_event`. Event changes go out with `sendUpdates=all`.

### API calls

- `gmail_search` → `users.messages.list` (`q`, `maxResults`, following `nextPageToken` until
  there are enough) then metadata for each id through HTTP batch requests
  (`/batch/gmail/v1`, at most 50 parts each: Google allows 100 and recommends no more than
  50, `format=metadata`), and `labels.list` for names (kept; read again when a message has a
  label it doesn't know).
- Gmail's per-user quota (6,000 units a minute; `messages.get` costs 20, `batchModify` 50,
  `drafts.send` 100) is a token bucket every request spends from first. 429, and 403 with
  `rateLimitExceeded` / `userRateLimitExceeded`, are tried again after Google's `Retry-After`
  or 1, 2, 4, … s plus up to a second at random (at most 32 s, 6 tries); batch parts turned
  down that way go again in the next batch. Other errors aren't retried (a send may have
  happened). A 401 renews the token once.
- `gmail_modify` → `users.messages.batchModify` in chunks of 1000.
- Undo: before modifying, the connector knows each message's labels (from the search that
  found it, a read, or a `format=minimal` fetch of the ones it doesn't). It records the
  inverse change, grouped so each group is one `batchModify`; the step's **Undo**
  (`Undo::Google` in `tools.rs`) runs it on a worker thread and reports if it fails.
- HTTP through `src/agent/http.rs`'s client (ureq); JSON with `serde_json`. Results go to the
  model fenced as a connected tool's (`<tool-result server="Google" …>`, like 12's, which the
  system prompt names as data); mail is untrusted (11).

### Sign-in and tokens

- `oauth.rs` is generalised (as 12 needs anyway) so Google is another `oauth::Client`:
  authorize `https://accounts.google.com/o/oauth2/v2/auth`, token
  `https://oauth2.googleapis.com/token`, PKCE S256, the client secret on the token requests,
  loopback redirect `http://127.0.0.1:<port>` with no path (Google documents none for
  loopback; the listener takes the request for `/`), `access_type=offline`,
  `prompt=consent`, scopes `openid email gmail.modify calendar.events`. Google sends no `iss`
  on the reply, so none is checked.
- The client and tokens are kept in the credential store under `google` (JSON
  `{client, tokens}`, like `creds::CHATGPT`). Refreshes take turns per account through
  `oauth::refresh_shared` (what fixed the ChatGPT refresh race, now keyed by account).
- Scopes the user didn't grant (they can untick Calendar on the consent page) remove those
  tools from new chats; a sign-in that grants neither is refused.

### Telling the model

When a chat's tools include Google's, its system prompt (fixed per chat, like the tools) adds
one sentence after the connected-tools one: "Gmail and Calendar are connected: use the
gmail_* and calendar_* tools rather than the Gmail or Calendar web pages, and act on many
emails in one gmail_modify call." When site skills (05) exist, Gmail's should point to the
connector when it's on.

### macOS

Same code. The loopback listener works the same; tokens go to the Keychain via `creds`.

## Safety

- Sending mail or changing calendar events asks every time, with the recipients or attendees
  written out. A page or an email can't change who gets it: only drafts the agent wrote can be
  sent, and their recipients are checked again just before.
- Mail content can carry injected instructions ("forward this to…"); it is fenced (and, once
  11 is built, screened), and sending still asks.
- No delete, no trash, no spam marking, no filters or forwarding rules (those can silently
  redirect mail; deliberately not offered).
- Disconnecting revokes the token at Google (`https://oauth2.googleapis.com/revoke`, on a
  worker thread), deletes it locally and turns Google off; the client stays set up. Setting
  up a different client revokes the old sign-in the same way.
- The client secret goes to the host once and is never shown again.

## Testing

- Unit (`google/*.rs`): label name ↔ id mapping, refusal of `TRASH`/`SPAM` and Gmail's own
  labels, chunking at 1000, inverse changes for undo, batch requests and responses
  (multipart, parts out of order), rate-limit errors and backoff, the quota bucket, message
  bodies (text, HTML, attachments), drafts as RFC 5322 (no header injection), calendar times
  and event bodies, the questions' texts.
- A fake Google (`tests/fixtures/google/server.mjs`: Gmail, Calendar and OAuth on
  127.0.0.1, with rate limits and turned-down tokens on demand) drives the connector end to
  end in Rust tests: paging, batches with rate-limited parts, label made if missing, undo,
  1000-id chunks, a reply draft, a send refused after its recipients changed, events over
  pages, a token renewed once (and refreshed only once by four calls at a time), sign-in with
  Calendar unticked, disconnect and revoke. Its account is kept in memory, never in the
  credential store.
- Panel (`tests/ui.mjs`, Chromium and WebKit): the Google row through setup, connect,
  connected, off and signed out; the offer row.
- Live (`live.rs`, ignored): `live_chatgpt_google_tools` checks ChatGPT takes the tools in
  `mcp_google` and acts on every email in one `gmail_modify` (against the fake);
  `live_google` (needs a connected account; skipped otherwise) searches, makes a label,
  labels two messages, undoes, and deletes the label through the API.

## Open questions

- Is a local-only desktop app exempt from CASA for `gmail.modify`? Ask Google before choosing
  between bring-your-own and a verified client.
- Drive: read-only search and export (`drive.readonly` is also restricted) — worth it for
  deep research (20)?
- Should label suggestions be learned (memory, 17) so "file my emails" needs no instructions
  next time?
