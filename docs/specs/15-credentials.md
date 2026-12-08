# 15. Signing in for the user

Status: Proposed · Phase 3 · Size L · Depends on: 10

## Problem

Any task behind a login stops at the login. The rules forbid it outright:
`policy::check_page` denies every password field ("The agent never touches password fields.
Ask the user to fill it in."), and the page script hides password values from `read_page`. That
is the right default, since the alternative most agents use is worse: the user pastes a
password into the chat and the model, the provider and the transcript all see it.

But the result is that routines (19), background tasks (08) and long jobs stall at every
expired session, waiting for a person.

## What others do

- **Aside Vault** (company docs, detailed): passwords, one-time-code secrets, passkeys and cards
  stay out of the model's context, transcripts and screenshots. The vault fills forms itself
  after checking the domain against an access policy; generates 6-digit codes; can fill API
  keys into request headers. Approval scopes: once, this task (up to 2 hours), always (macOS,
  expires after 30 days unused). Every approval needs Touch ID / Windows Hello / the system
  password. Cards always ask, even in its most permissive mode. A 30-day activity log of fills,
  prompts and refusals. Saved logins default to *Allow*, which a reviewer flagged (MakerStack,
  docs-based).
- **Comet** keeps passwords in the OS keychain and says the assistant has no access to
  passwords or payment data; the agent stops and asks the user to sign in (official help page;
  TestingCatalog, independent).

## Goal

- The user can let the agent sign in to a site with a saved login, without the model ever
  seeing the password.
- One-time codes from an authenticator secret are filled the same way.
- Every use is approved at a scope the user picks, and logged.
- Payment cards can be filled, always with a question.

## Non-goals

- Reading WebView2's built-in password manager. We turn on its password saving and autofill
  for the user (`SetIsPasswordAutosaveEnabled`, `SetIsGeneralAutofillEnabled` in
  `configure_tab`, `src/win/mod.rs`), but WebView2 has no API to list or fill those entries,
  and the DevTools `Autofill` domain is for testing cards only. So the agent's logins are a
  separate, explicit list. (The user's own autofill keeps working as today.)
- Passkeys, SMS codes, email codes, captchas: handed to the user (07's handoff).
- Syncing the vault across devices.

## What the user sees

1. Panel menu → **Sign-ins the agent can use**. Empty at first. **Add** asks for the site,
   username, password, and optionally the authenticator setup key ("for 6-digit codes").
   **Import** takes the CSV that Edge and Chrome export (`name,url,username,password`).
2. Each entry shows site, username, and **When the agent may use it**: *Ask every time*
   (default), *Ask once per task*, *Always*, *Never*. A card offers only *Ask every time* and
   *Never*. *Always* goes back to *Ask every time* after 30 days unused (the entry says so).
3. In a task:

   > Signing in to github.com
   > **Sign in to github.com as octo-me?** The agent fills the saved password; it can't see it.
   > [Allow for this task] [Just this once] [No]

   Choosing an option that lasts beyond this once asks for Windows Hello / Touch ID first.
   While it asks, the question's answers wait (No still works); if it says no, times out (2
   minutes) or isn't set up, the question stays with why, and *Just this once* still works.
   *Just this once* covers one sign-in (both pages of a two-step one) for 5 minutes. A code
   for an account the agent signed in to in this task needs no second question.
4. The step finishes: "Signed in to github.com as octo-me". If the site then asks for an SMS
   code: "github.com wants a code sent to your phone. **Take over**" (07).
5. **Activity** in the same view: time, site, account, task, and Filled / Refused /
   Declined (with why), for 30 days.

## Design

### Storage

- Index without secrets: `vault.json` in the profile (`session::user_data_dir()`), written with
  the same atomic writer as `agent.json`: `[{id, site, origins:[…], username, kind:"login"|"card",
  policy:"ask"|"task"|"always"|"never", added, last_used, always_since, lapsed, totp}]`. On
  load each entry's origins are checked again (https, no userinfo), so an edited file can't
  widen a match. (`src/agent/vault/`: the index, matching, decisions and log; `totp.rs`,
  `csv.rs`, `verify.rs`.)
- Secrets via `creds::save("vault:<id>", json)` → `{password, totp_secret}` or
  `{number, month, year, cvc, name}`. Long values already split across entries on Windows
  (`creds.rs`). A card's number must pass the Luhn check; its label (`Visa ·· 4242`) stands in
  for the username.
- Log: `vault-log.json`, the last 30 days, no secrets.

### Tools the model sees

| Tool | Parameters | Returns |
|---|---|---|
| `sign_in` | `tab_id` (optional), `username` (optional, to pick between several saved for the site), `submit` (default true) | a sentence and `{ok, filled: ["username","password"], submitted, account: "octo-me"}`, or a reason (pointing at `ask_user_to` when nothing is saved) |
| `fill_code` | `ref` (optional: the code field; otherwise the page's one-time-code field) | `{ok}` |
| `fill_card` | `tab_id` (optional) | `{ok, card: "Visa ·· 4242"}` |
| `list_sign_ins` | — | sites and usernames available (no secrets, no policy details; not *Never* entries, nor sites that are *No access* or *Read only*) |

None returns a secret. `read_page` keeps hiding password values (`hidesValue` in the page
script), and also hides every value filled from the vault and any `one-time-code` field;
screenshots show the browser's own masking.

### Filling

1. The browser, not the page, gives the tab's origin. The page script gets new functions
   `loginForm()`, `codeField({ref?})` and `cardForm()` that find the fields (username,
   password and submit button; the one-time-code field; the card's fields in the form holding
   its number) by `autocomplete` attributes first, then types and labels, in the top frame or a
   same-origin frame only, and return their refs and the frame's origin, which must be the tab's.
   Hidden and off-page fields (honeypots) are skipped. A page asking only for the username
   (step one of two) gives no password; a sign-up or password change (`new-password`, or two
   unmarked password fields in one form) is refused. A form in a cross-origin frame is refused
   (a frame whose address or title says it's a sign-in or a payment form is reported as such).
2. The saved entry must match the origin exactly by scheme and host (`https` only; a saved
   `github.com` matches `github.com` and `www.github.com`, not `github.com.evil.io` nor
   `gist.github.com`, which needs its own entry; a saved port matches only that port; an
   address with a user name in it never matches). The match is done in Rust with
   `policy::parse_url` (which also turns IDN hosts into punycode), never by the model.
3. Rust asks per the entry's policy (new `Approval::SignIn { origin, username, id, code }`,
   which also asks about codes, and `Approval::Card { origin, card, id }` in `policy.rs`).
4. Values go straight from the credential store into the page: on Windows by `focusField(ref)`
   (which empties the field) and `Input.insertText` through `View::cdp` (real typing; pages
   can't tell it from the user's), checked with `fieldState(ref)` (its length only); when that
   route fails or the page doesn't take it as typed, and on macOS, and for lists (a card's
   expiry), through a page-script function `fillSecret({ref, value})` that sets the value and
   fires `input`/`change`. Before each value goes in, the tab must still be on the entry's
   origin; a navigation stops the fill. The value is never placed in a `ToolResult`, a `Row`,
   the log or any webview other than the target tab. The Rust strings holding it are dropped
   right after (`zeroize` crate).
5. TOTP: RFC 6238 (SHA-1, 30 s, 6 digits) computed in Rust from the base32 secret.

### Rule changes in `policy.rs`

- `check_page` still denies `type_text` into password fields. `sign_in` is the only way a
  password field is filled, and only with a vault value for that exact origin.
- The sign-in tab rule (`signin_tab`: the agent's own OAuth tabs for ChatGPT, MCP and Google)
  is unchanged: never touched.
- Cards: `fill_card` asks every time, whatever the entry's policy. No "always" for cards.
- An entry set to *Never* is invisible to `list_sign_ins`.
- `check_sign_in` (10): a *No access* site never gets a login and a *Read only* one never has
  one typed in, and the "Click and type on pages" switch applies. On a site that isn't listed,
  the sign-in question stands in for 10's "may the agent act here" question. Only `https` pages.

### User verification

Turning an entry to *Always*, or answering *Allow for this task*, requires Windows Hello
(`Windows.Security.Credentials.UI.UserConsentVerifier`) or Touch ID
(`LAContext evaluatePolicy`, via objc2). *Ask every time* answers need only the panel click.
"This task" approvals end when the task finishes or after 2 hours. They belong to that one
task: with several tasks running (spec 08), another task asks again, and a Windows Hello or
Touch ID answer goes to the task that asked even if another is in front. When neither is set up, the
question says so and offers *Just this once* (the `CredUIPromptForWindowsCredentials` fallback
isn't built; see Open questions).

### macOS

Keychain through `creds`; `fillSecret` instead of DevTools typing; Touch ID for verification.

## Safety

- The model, the provider, the transcript, screenshots and the logs never contain a secret.
- Phishing: a lookalike domain or a cross-origin frame gets nothing, because the match is exact
  and done by the browser.
- A page can't trigger a fill; only a `sign_in` call can, and it asks unless the user chose
  otherwise for that entry.
- The default is *Ask every time*, unlike Aside's *Allow*.
- Prompt injection can at most cause a sign-in to a site the user already saved, with the
  account they saved, after the question (unless they chose *Always*).

## Testing

- Unit: origin matching table (subdomains, lookalikes, http, ports, IDN), TOTP against
  RFC 6238 test vectors, CSV import (quotes, commas, missing fields), card policy can't be
  "always", log has no secrets (scan for the test password).
- `tests/agent-page.mjs`: `loginForm()` on fixture pages (classic form, two-step
  username-then-password, cross-origin iframe refused, `autocomplete=one-time-code`).
- A Rust test that a `ToolResult` from `sign_in` serialises without the password.

## Open questions

- Should a successful sign-in offer to save the login (as browsers do) when the user typed it
  during a take-over?
- Is Windows Hello available on every machine we support, and what's the fallback when not
  (the Windows password prompt via `CredUIPromptForWindowsCredentials`)?
- Fill API keys into request headers like Aside? Only useful with 12/13; probably not.
