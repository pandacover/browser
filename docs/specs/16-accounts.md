# 16. Several accounts on one site

Status: Built (see "As built" at the end) · Phase 3 · Size L · Depends on: 08

## Problem

Every tab shares one set of cookies: all webviews come from one WebView2 environment over one
profile folder (`session::user_data_dir()`; `create_view` in `src/win/mod.rs` calls
`CreateCoreWebView2Controller` with no options). So the browser can be signed in to one Google
account, one Instagram, one Shopify admin at a time (bar sites that switch accounts
themselves).

Tasks that need two accounts can't be done:

- "Post this to our US and Japan Instagram accounts."
- "Compare what my personal and work Google calendars have on Friday."
- "Check the order as a logged-out customer would see it."

And a background task (08) that signs in somewhere replaces the user's own session in the tabs
they are using.

## What others do

- **Aside** gives a task its own temporary cookie jar inside the profile, so a task can use
  several accounts on a site without signing the user out; it clears after about an hour idle
  or on restart. Google, Slack and Notion use their own account switching instead. Aside 2.0
  adds *sub-profiles*, described as "reusable … with its own cookies and sign-ins", with the
  example of posting to three Instagram accounts. The docs (temporary) and the 2.0 notes
  (reusable) disagree. Retrying a blocked site in fresh sub-profiles makes the block worse,
  its troubleshooting page warns (company docs and changelog).
- **Comet**: nothing documented; it works in the user's one session.

## Goal

- Tabs can belong to a **profile**: a separate cookie jar and storage, with its own sign-ins.
- **Saved profiles** keep their sign-ins across restarts ("Work", "Client A").
- **Temporary profiles** last for one task and are wiped after.
- The agent can open a tab in a given profile, or in a new temporary one.
- It's always visible which profile a tab is in.

## Non-goals

- Separate history, bookmarks, extensions or settings per profile. Only site data differs. The
  library (`library.json`) stays shared.
- A separate window per profile (the Chrome/Edge model). Profiles are per tab.
- Rotating profiles to get around a site's blocks.

## What the user sees

- **Default.** Nothing changes: every tab is in the main profile, no badge.
- **Menu.** Right-click a tab → **Open in profile ▸** Main · Work · Client A · New profile…
  · Temporary. The command bar gets "Open in profile…" too.
- **Badge.** A tab in another profile shows a small coloured initial on its favicon ("W" in the
  profile's colour) and the profile name in its tooltip and toolbar address area: "Work ·
  mail.google.com".
- **Spaces.** A space can set a default profile (space menu → **Profile for new tabs** ▸).
  New tabs in that space open in it; tabs moved into the space keep theirs.
- **Agent.** Steps say which profile: "Opening instagram.com (Japan account)". A temporary one:
  "Opening shop.example.com in a temporary profile (signed out)".
- **Managing.** The space selector → **Profiles…**: rename, recolour, **Sign out of
  everything** (clears its data), **Delete** (closes its tabs after a question).

## Design

### Engine

**Windows.** WebView2 profiles: `ICoreWebView2Environment10::CreateCoreWebView2ControllerOptions`,
`SetProfileName(name)`, then `CreateCoreWebView2ControllerWithOptions`. One environment (one
browser process group) hosts all profiles; each named profile has its own folder under the
user-data folder, with its own cookies, storage and cache.
- Saved profile → `ProfileName = "p-<id>"`.
- Temporary profile → `ProfileName = "t-<id>"` with `SetIsInPrivateModeEnabled(true)`: WebView2
  keeps its data in memory and drops it when the last webview using that name closes. That
  matches "wiped after the task" with no cleanup code.
- Clearing a saved profile: `ICoreWebView2Profile2::ClearBrowsingDataAll`. Deleting:
  `ICoreWebView2Profile8::Delete` after its webviews are closed.
- *To verify:* the minimum WebView2 runtime for these interfaces (all in current Evergreen
  runtimes), and that password autosave (`configure_tab`) stays per profile.

**macOS.** `WKWebsiteDataStore(forIdentifier:)` (macOS 14+) gives a persistent store per
identifier; wry exposes it as `WebViewBuilder::with_data_store_identifier([u8; 16])`. Temporary
profiles need one non-persistent store shared by several webviews; wry's `with_incognito(true)`
makes a new non-persistent store per webview, so a temporary profile is one tab on macOS until
wry allows sharing a store. *To verify* in wry 0.57; on macOS 13 profiles are unavailable and
the menu entry is hidden.

### Browser state (`src/browser.rs`, `src/session.rs`)

- New `struct Profile { id: ProfileId, name, color, temporary: bool }` in `Browser`, kept in
  `session.json` (saved ones only).
- `Tab` gains `profile: Option<ProfileId>` (`None` = main). `SavedTab` gains `profile`; a tab
  whose temporary profile is gone isn't restored.
- `Space` gains `profile: Option<ProfileId>` (default for new tabs).
- `create_view` takes the profile and passes options; the tab's webview is created in it.
  Moving a tab to another profile means reloading it in a new webview (same URL, new cookies),
  so it's offered only from the menu, not by dragging.
- `tab_json` (sidebar state) gains `profile: {initial, color, name}` for the badge.

### Tools the model sees

- `open_tab` gains `profile` (string, optional): a saved profile's name, `"main"`, or `"new
  temporary"`. A new temporary profile belongs to the current task; it ends when its last tab
  closes (see "As built").
- `list_profiles` → `[{name, color, temporary, tabs: n}]` (Read).
- `get_browser_state` includes each tab's profile.
- No tool creates saved profiles or deletes anything; the user does that.

With background tasks (08), each task can be started in a temporary profile ("Use a separate
sign-in for this task" in the task's options), so it never changes the user's sessions.

### Rules and sign-ins

- Site permissions (`Grants.sites`, 10) stay per site, across profiles: the user trusts the
  agent on github.com, whichever account.
- Saved sign-ins (15) can be tied to a profile: an entry "instagram.com · japan_store · profile
  Japan". `sign_in` in a tab uses the entries for that tab's profile first.
- The agent never opens the sign-in tabs (ChatGPT, MCP, Google connector) in another profile;
  those always use the main one.

## Safety

- A temporary profile can't see the user's signed-in sessions; good for tasks the user wants
  isolated, and the default for routines that don't need the user's accounts (19).
- The profile is always visible on the tab and in step text, so the user knows which account
  the agent is acting as.
- Deleting a saved profile asks; its data is cleared before the folder is removed.

## Testing

- Unit: session round trip with profiles (saved restored, temporary dropped), space defaults,
  `open_tab` parameter validation, `tab_json` badge fields.
- macOS: `cargo check` for the wry calls (no Mac runtime here).
- Windows: profile isolation can only be shown in real webviews; add an `e2e.mjs` check (run by
  the user): set a cookie in a tab in profile A, confirm a tab in profile B doesn't see it, and
  that a temporary profile's cookie is gone after its tab closes.

## As built

- **Where it is.** `src/browser/profiles.rs` holds the decisions as pure functions (names and
  colours, which profile a new tab gets, the agent's `profile` argument, step text, the vault
  hook) with unit tests; `profiles_run.rs` connects them to tabs, the sidebar, the command bar
  and the agent. `session.rs` saves `profiles`, `nextProfile`, each tab's and space's
  `profile`. Profile ids are never reused, so a deleted profile's folder name isn't either.
- **Platforms, exactly.**
  - Windows: on when the WebView2 runtime has `ICoreWebView2Environment10` (controller
    options); otherwise the menus are hidden and every tab is in main. Saved profile =
    `ProfileName "p-<id>"`; temporary = `"t-<id>"` with InPrivate on, shared by all its tabs.
    Sign out of everything = `ICoreWebView2Profile2::ClearBrowsingDataAll` (open tabs reload
    when it's done); Delete = clear, then `ICoreWebView2Profile8::Delete` once its tabs are
    closed. The profile object comes from a hidden, unparented controller made for the call.
  - macOS 14+: saved profile = `with_data_store_identifier(store)` (a random 16-byte id kept in
    the session); temporary = `with_incognito(true)`, so **a temporary profile holds one tab**:
    "Open in profile" skips temporary profiles that already have a tab, the agent's
    `profile: "Temporary 1"` is refused when it has one ("use new temporary"), a popup from a
    temporary tab gets a new temporary profile, and a separate-sign-in task gets a new one
    per tab. Clear = `removeDataOfTypes` over all types; Delete = clear, then
    `WebView::remove_data_store` (WebKit may log that the store is still in use while its
    last webview is going away; the data is cleared either way).
  - macOS 13 and older: profiles are off (menus hidden, tabs in main). wry's
    `with_data_store_identifier` silently uses the default store there, so the browser
    checks the OS version itself.
- **A temporary profile ends when its last tab closes**, not when its task ends. That's when
  WebView2 drops an InPrivate profile anyway. A background task's agent tabs close 15 minutes
  after it ends (08's linger), taking the profile with them; a foreground task's tabs are the
  user's after it ends, and stay signed in until closed. Temporary tabs aren't saved, so
  after a restart they're gone.
- **Separate sign-in** is offered for background tasks only (Send menu → "Run with a separate
  sign-in", when profiles are on): its tabs open in its own temporary profile unless the model
  names one with `profile`.
- **New tabs.** A popup or `window.open` opens in its opener's profile; tabs the user opens
  use the space's default; sign-in tabs always use main. Tabs moved to another space keep
  their profile.
- **Moving a tab** to another profile makes a new webview for the same URL (history starts
  over). It's refused while a task holds the tab and for sign-in tabs. The command bar's
  entries are "Open in profile: Work" and the like, for the active tab.
- **Managing** is in the space selector → **Profiles…** (rename, colour, Sign out of
  everything, Delete, each with a question where the spec asks). Names are unique (any
  case), at most 40 characters, and can't be "main", "new temporary" or "Temporary N"
  (those are temporary profiles' names). Temporary profiles are grey and can't be renamed.
- **The agent.** `open_tab {profile}` accepts a saved profile's name (any case), `"main"`,
  `"new temporary"` or the task's own temporary profile ("Temporary 2"); another task's
  temporary profile is refused. Errors list the profiles. `get_browser_state` names a tab's
  profile only when it isn't main. `restore_archived` uses the space's default.
- **Sign-ins (15).** A saved login can prefer a saved profile from the Sign-ins view. In a
  matching tab, `sign_in` tries that profile's logins first, then logins with no preferred
  profile. It asks for the username if the match is ambiguous. Deleting a profile keeps its
  saved logins and clears their preference.
- **Not built:** Ctrl+Shift+T reopens a closed tab in the space's default profile, not the one
  it had. Nothing copies cookies into a temporary profile (open question).
- **Tested:** `cargo test profiles` and the session and browser tests (round trip, temporary
  tabs not saved, deleting a profile), `actions` (the parameter), and the sidebar, toolbar,
  agent panel and command bar in `tests/ui.mjs` (Chromium and WebKit). Isolation in real
  webviews is the `e2e.mjs` check "profiles keep cookies apart…", run by the user. macOS is
  compiled (`cargo check --target aarch64-apple-darwin`), never run; password autosave per
  profile hasn't been checked in a running browser.

## Open questions

- Should a temporary profile be able to start from a copy of the main profile's cookies for one
  site ("same account, separate tab state")? Useful, but copying cookies is invasive.
- How many saved profiles before memory use matters (each profile's renderer processes)?
- Show profiles in the sidebar as a filter, or only as badges?
