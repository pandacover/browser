# Browser

A lightweight browser for Windows and macOS: a small native Rust shell around the system's
web engine, Microsoft Edge WebView2 on Windows and WebKit (Safari's engine) on macOS. Tabs live
in a vertical sidebar beside a rounded page in a window with no standard title bar. A toolbar across the top of the page holds the sidebar
button, back, forward, reload, the omnibox (the page's address, with copy link inside it), the
bookmark icon beside it, Split and the **Agent** button. Window controls stay in the upper right.
The sidebar's title is the current space, a selector for switching spaces. (It has no product name yet; the UI deliberately shows none.)

An **agent** is built in: ask it in the panel (Ctrl+J), from the command bar or on the new tab
page, and it reads your tabs and acts in them (opens, reads, clicks, types, organizes tabs and
spaces), asking first before anything risky. It runs on your own Anthropic or OpenAI key, or
your ChatGPT plan. See [The agent](#the-agent).

Arc-style tab handling: **spaces** (separate tabs and site sign-ins, each with a name and color),
**pinned tabs** above **New tab**, unpinned tabs left unseen for 12 hours
**archived** automatically, **tab groups** within a space, **split view** (two tabs side by side),
and **history and bookmarks** searched from the command bar.

## Run

Install the Windows x64 setup or drag Browser from the Apple Silicon disk image into
Applications. Both are available from [GitHub releases](https://github.com/pandacover/browser/releases).
Windows setup is unsigned. The Mac bundle is ad-hoc signed and isn’t notarized.

Installed copies check for updates in the background. When the sidebar offers a new version,
click it to download. Once it’s ready, choose **Restart to update** or quit normally to install
it. Open **Settings** from the space selector (Ctrl+, on Windows or ⌘, on macOS) and select
**Check for updates** to check manually. Portable and development builds can check the release
feed and open the release page. Installed builds can also download and install updates in place.

### Customize a Space

Open the Space menu and choose **Customize appearance…** or go to **Settings → Appearance**.
The editor previews the current Space across the browser. Choose **Apply** to keep it or
**Cancel** or Esc to discard it. **Reset space** previews the original flat tint.

- **Color** lets you drag one to three points, edit hex values and adjust intensity and grain.
  The arrow keys move the selected point. Hold Shift for larger steps.
- **Background** includes six offline scenes. Choose a JPEG, PNG or WebP to use your own.
  Drag the preview to position it, or use the arrow keys. Adjust zoom, blur and dimming.
  **Use image colors** suggests a palette from the picture.
- **Materials** offers Solid, Frosted and Glass. Expand **Surface opacity** for separate
  controls for the sidebar, toolbar, tab list and agent panel. A minimum tint protects legibility.
  The tab list sits on top of the sidebar. Website content stays opaque.
- **Themes** saves a named copy of the current preview for other Spaces. Saving, renaming
  and deleting a theme take effect immediately. Existing Spaces retain their applied copies.

The editor processes photos locally. It saves a resized JPEG in the browser's
`wallpapers` data folder when you apply it or save a theme. Only its ID goes into
`session.json`. The original stays untouched. On startup the browser removes unused
copies once neither the session nor its recovery backup references them.

### Performance and Data Saver

Open **Settings → Performance**. All nine switches start off. **Data Saver** enables them together across spaces. Turning Data Saver off restores the previous switches. Changing a switch while Data Saver is on makes the current choices your custom settings. Reload an open page to apply all changes.

- **Block ads** and **Block trackers** filter subresources from separate lists of known domains. Browser keeps these lists locally. Pages can still contain first-party ads and tracking.
- **Prevent autoplay** pauses ordinary media until the first pointer or keyboard interaction in the main document. **Defer offscreen media** asks the engine to lazy-load images and frames without explicit loading instructions and reduce audio and video preloading. The engine may already have started some downloads.
- **Prioritize visible tabs** gives active pages a head start of up to three seconds before starting queued background loads, then admits one per timer tick while the page stays busy. Opening a waiting tab starts it immediately. Fewer parallel agent tasks start during a visible load.
- **Adapt to device resources** reduces parallel work based on available CPU cores, Windows memory pressure and Mac memory or Low Power Mode. On Windows, eligible idle tabs can sleep after two minutes, or 30 seconds under pressure. Visible tabs, active agent work, playing audio and loading pages are protected from early suspension.
- **Read pages early** lets the agent check for useful text once the document is ready. Interactions and follow-up reads keep their normal checks. **Lightweight research** skips images, media, fonts and external scripts on eligible HTTPS pages opened by research readers. The same browser profile handles sign-ins, redirects and caching. Inline scripts still run. If a page needs scripts, the reader can retry the original permitted address once. It reports an incomplete source when a retry is unsafe.
- **Preconnect to Google** allows an early connection to www.google.com when a multiword query looks like a search in the command bar or in **Go** mode. Google can see the connection before you press Enter. The hint contains no query text. The engine controls connection reuse.

Use **Site exceptions** for pages that rely on blocked resources. Enter the exact hostname, such as `www.example.com`. This exempts the site from request filtering, media changes and early reads. Adding `www.google.com` also disables search preconnection. Scheduling applies across tabs.

The command bar retains up to eight recent local history and bookmark searches in memory for up to 30 seconds of reuse. History and bookmark edits invalidate the results. See [the benchmark guide](docs/performance-benchmark.md) for repeatable throttling tests.

### Import from Arc

Open **Settings → Import → Import from this computer** to copy supported data from
Arc's local profile. You can also select an Arc backup folder, its `StorableSidebar.json`, or
`Arc Data Export.md` from Arc's **Settings → Advanced → Export Data**. Pinned tabs stay in
their original spaces, and profile-wide Favorites become pins in each space using that Arc
profile. Favorites for a profile with no space become bookmarks. Reimport the same Arc
sidebar to add Favorites to spaces imported by an earlier version. Folder contents come
over as individual tabs, and Markdown links are pinned. Local profiles also bring over
archived tabs, bookmarks and browsing history within Browser's normal 90-day history window.

In Arc, open `arc://password-manager/settings` and export your passwords to CSV. Switch to
the destination space in Browser, open **Settings → Passwords**, and select **Import
password CSV…**. Check the space name before choosing the file. Browser saves supported
HTTPS logins to that space in the encrypted vault and keeps existing passwords for the
same site and username there. Repeat in any other space that needs those logins.
**Manage sign-ins** opens **Library → Saved passwords**. Delete the CSV once you've
verified the import. Sites require a fresh sign-in. Cookies, passkeys, extensions, and
Arc-specific items such as Easels or Boosts stay in Arc.

Build the browser UI with Node.js 22.12 or newer before running or packaging the app.
Vite writes one independent script per webview into `ui/`. Run `npm --prefix browser-ui run watch`
during UI development. After rebuilding, use Ctrl+Shift+F5 in the sidebar or toolbar to reload
the window controls, and reload any built-in tabs you are editing.

```powershell
npm --prefix browser-ui ci
npm --prefix browser-ui run build
cargo run                                # restores your last session (or opens a new tab)
cargo run -- example.com github.com      # restores your workspace and opens these URLs
cargo build --release                    # small exe, see target dir below
```

Windows needs the Rust MSVC toolchain and the WebView2 runtime (ships with Windows 11).
Build output goes to `C:/Users/luvma/.cargo-target/singularity-browser` (see
`.cargo/config.toml`) so OneDrive doesn't sync build artifacts. The exe is `browser.exe`.

macOS needs Rust and the Xcode command line tools (`xcode-select --install`); WebKit ships
with the system. The same commands work. `.cargo/config.toml` holds a Windows path, so on a Mac
set your own build folder first, or cargo makes a folder named `C:` inside the project:

```sh
export CARGO_TARGET_DIR=~/.cargo-target/browser
cargo run
```

## Layout

| Path | What it is |
|---|---|
| `src/main.rs` | Picks the platform and starts it |
| `src/browser.rs` | The browser itself, the same on both systems: tabs, spaces, pinning, archiving, split view, layout and the sidebar slide, UI messaging, tab sleeping, fullscreen. Everything native goes through `platform::Host` (the window, its panes, timers) and `platform::View` (one webview) |
| `src/browser/agent_run.rs` | The agent's side of the browser: its panel and dock, their messages, setup and sign-in, and the run loop (one tool call at a time, questions, undo, stop); `agent_run/connections.rs`: connected MCP servers in a chat and the Tools and connections view; `agent_run/sign_in.rs`: filling saved sign-ins, codes and cards, their questions and the Sign-ins view |
| `src/browser/entry.rs` | Ways into the agent from a page: the selection pill and its quick actions (through `ui/page-entry.js`), Ctrl+Shift+J, the page's context menu (Windows) and the toolbar's page button |
| `src/browser/profiles.rs` | Separate sign-in stores and the rules for assigning tabs to them (unit tested). `profiles_run.rs` connects the stores to tabs, spaces and the agent |
| `src/browser/page_kind.rs` | What the page button knows about a page (Gmail threads for now; site skills plug in here) |
| `src/browser/context.rs` | What a message points at besides its words (`@` mentions of tabs, spaces and bookmarks; a selection, link, image or item from a page) and the blocks the model gets for them, and the recent-history block |
| `src/voice/` | Voice: the dictation state machine over a `Recognizer` trait (`mod.rs`, unit tested), SAPI on Windows (`win.rs`), the Speech framework and AVFAudio on macOS (`mac.rs`); `src/browser/voice_run.rs` connects it to the hotkey, the pages and the agent; `ui/dictation.js` fills the field. `macos/Info.plist` (embedded by build.rs) holds the reasons macOS shows for the microphone and speech recognition |
| `src/outside/`, `src/browser/outside.rs` | Other apps using the browser (spec 21): the local channel (a named pipe, `channel_win.rs`; a Unix socket, `channel_unix.rs`), its line protocol, the server and the broker (approval, Allow once, rate limit), `clients.json`, the tools apps get, `browser --mcp` (an MCP server on stdio relaying to the running browser) and `browser --task`; `src/browser/outside.rs` runs apps' calls as tasks |
| `src/browser/tools.rs` | What each agent tool does: browser actions, page reading and acting through `ui/agent-page.js`, undo, the command bar's actions |
| `src/browser/files.rs` | The agent's files in the browser: saving, listing and reading files, uploading into a page's file input, the downloads it causes, the panel's outputs and shared folders |
| `src/actions.rs` | Every action in one list: the agent's tool definitions and their input checks, the command bar's actions and shortcuts |
| `src/agent/` | The model side: Anthropic and OpenAI/ChatGPT clients (`anthropic.rs`, `openai.rs`, streamed `sse.rs` over `http.rs`), the worker thread (`worker.rs`), quick actions on selected text (`quick.rs`), Sign in with ChatGPT and other OAuth sign-ins (`oauth.rs`), keys in the system's credential store (`creds.rs`), the safety rules (`policy.rs`), conversation types (`types.rs`), the step budget and check-ins (`budget.rs`), rolling summaries and trimming (`compact.rs`, `trim.rs`), saved chats (`chats.rs`), memory (`memory.rs`), MCP servers (`mcp/`: protocol, stdio and HTTP transports, sign-in, the manager), Gmail and Calendar (`google/`: the built-in connector, its API calls, batches, quota and undo), the places it may keep and read files and the checks on paths (`files.rs`, unit tested), saved sign-ins and cards (`vault/`: exact-origin matching, when each may be used, the activity log, 6-digit codes, CSV import, Windows Hello and Touch ID; unit tested) |
| `src/library.rs` | History, bookmarks and archived tabs, and the search over them (unit tested) |
| `src/prompts.rs` | Saved prompts (`prompts.json`): saving, renaming, most recently used first, sharing as text |
| `src/agent/routines.rs` | Routines (`routines.json`): schedules in local time across daylight saving and time zone moves, what's due (missed runs once, two at a time, the 15-minute floor), Needs attention, page-change checks, each routine's notes (`memory/routines/`) — no browser, unit tested; `src/browser/agent_run/routines.rs` runs them as unattended background tasks, checks pages in hidden agent tabs and answers the Routines view |
| `src/win/login.rs`, `src/mac/login.rs` | Start at login for routines: the `Run` registry value and the notification-area icon (Windows), `SMAppService` (macOS) |
| `src/session.rs` | Profile folder; saving and restoring spaces, tabs, the split, sidebar and window placement; where the library is kept |
| `src/theme.rs` | Light/dark palette shared with the CSS |
| `src/win/mod.rs` | Windows: Win32 window and message loop, WebView2 setup and events, keyboard shortcuts |
| `src/win/frame.rs` | Windows: custom window frame (no title bar), hit-testing, the child "panes" that hold webviews, the command bar's popup window |
| `src/win/files.rs`, `src/mac/files.rs` | Downloads in tabs, the Downloads folder, the folder picker, opening a file or showing it in its folder |
| `src/mac/mod.rs` | macOS: the window (tao), WebKit webviews (wry), pane views, the menu bar and its shortcuts (muda), timers |
| `build.rs`, `app.manifest` | Embeds the Windows app manifest (OS compatibility, DPI awareness, modern dialogs) |
| `browser-ui/Sidebar.svelte`, `ui/chrome.css` | Sidebar: the space selector (its title), pinned and unpinned tabs with their hover buttons, tab and space menus, space dots, archive button (its own webview, at `https://browser.ui/` on Windows and `browser://ui/` on macOS) |
| `browser-ui/Toolbar.svelte`, `ui/toolbar.css` | The toolbar across the top of a page card: the sidebar button (first card), back, forward, reload, the omnibox with copy link, the bookmark icon, Split and, when the agent is closed, the Agent and window buttons (last card). One webview per card (two in split view), each showing the tab in its card |
| `browser-ui/CommandBar.svelte`, `ui/command.css` | Command bar (Ctrl+T / Ctrl+L): address or search, ask the agent, open tabs, actions, bookmarks and history; also the archive search |
| `browser-ui/Settings.svelte`, `browser-ui/Library.svelte` | Built-in settings and library views, with Bits UI controls |
| `ui/address.js` | Turns typed text into a URL or search |
| `browser-ui/ComposerContents.svelte`, `ui/composer.js` | The composer's `/` (saved prompts) and `@` (mentions) menus and mention chips, shared by the agent panel, the command bar and the new tab page |
| `browser-ui/NewTab.svelte` | New tab page: "Where to next?", one box to ask the agent or go to a site, and a few recent sites |
| `browser-ui/Agent.svelte`, `browser-ui/AgentPanel.svelte`, `ui/agent.css` | Svelte views for the full-height agent sidebar and the compact dock shown over the page when the panel is closed |
| `ui/agent-page.js` | Injected into web pages for the agent: reads the page, locates targets, types, scrolls, and draws the agent cursor, reading sweep, and edge glow |
| `ui/page-entry.js` | Injected into web pages once they load: reports the selection and draws the selection pill and the quick-action card (closed shadow root) |
| `ui/tokens.css`, `ui/fonts/` | Shared colors, type and spacing for every UI page; Inter (OFL), bundled |
| `ui/prototype/agent-native.html` | The design prototype the UI follows |
| `ui/mac-host.js` | macOS: gives the UI pages the `chrome.webview` object they use on Windows, over wry's IPC |
| `tests/` | `address.test.js` (unit), `ui.mjs` (sidebar, toolbar, command bar, new tab and agent pages, headless, fake host), `agent-page.mjs` (the page script against `tests/fixtures/agent/`, headless), `e2e.mjs` (drives the real browser, Windows); `fixtures/mcp/server.mjs`, a fake MCP server, and `fixtures/google/server.mjs`, a fake Gmail, Calendar and Google sign-in, for `cargo test` |

### How it fits together

- **One browser, two shells.** `browser.rs` holds all the state and logic and calls only
  `platform::Host` and `platform::View`. `src/win` implements them with Win32 and WebView2,
  `src/mac` with AppKit and WebKit. A feature written in `browser.rs` and `ui/` works on both;
  only something the engine itself must do needs a method in each platform.
- **One shared WebView2 environment** (Windows). All tabs share one browser process, one GPU
  process and one network process. Each tab has its own renderer process.
- **The Rust side owns all state.** Webview callbacks only queue an `Event`; the event loop
  handles events one at a time (no re-entrancy). After each batch, the full tab list is sent to
  the UI as one JSON message, and the UI just renders it.
- **UI → Rust:** `chrome.webview.postMessage(JSON.stringify({cmd, ...}))`. Commands:
  `navigate, back, forward, reload, stop, newTab, closeTab, activate, moveTab {id, to, pinned?}, reopenTab, toggleMute, focusContent, reloadUi`,
  `pin, unpin, resetPin, setPinHere, clearToday, openArchive, toggleBookmark, pickSplitTab {id}, separate`,
  `switchSpace, newSpace, renameSpace, spaceColor, deleteSpace, moveToSpace {id, space}`,
  plus `openCommandBar, toggleSidebar, sidebarWidth, minimize, maximize, close, dragWindow` for the window,
  and `search` (the search row), `askAboutTab {id}` and `agentSite {id, level}` for the agent.
  Each card's toolbar sends `back, forward, reload, stop, openCommandBar, toggleBookmark, pickSplitTab, toggleAgent, pageItem` (plus
  `ready, toggleSidebar, minimize, maximize, close, dragWindow, reloadUi`), and gets
  `{type: "state", tab, bookmarked, inactive, color, sidebarButton, windowButtons, sidebar, maximized, split, agent, running, pageItem}`
  for the tab in its card. The first toolbar leaves space for the sidebar toggle. The last toolbar
  hosts the Windows controls while the agent is closed. Each toolbar's page commands act on its tab, which first becomes the active one (in
  split view, the other side may be active), so Ctrl+L from either card edits that card's address.
  The command bar sends `present {height}`, `height`, `query {text, seq}` (answered with
  `{type: "suggestions", seq, items}`), `submit {url, newTab}`, `switchTab {id}`, `restore {url}`,
  `splitWith {source, id}` and `separateSplit {source}` from the split picker,
  `ask {text, mentions?}` (to the agent), `composerItems {kind, query, seq}` and `promptUsed {id}` (its `/` and `@` menus), `runAction {name}` (one of the `actions` it was opened with) and `close`.
  The new tab page sends `{cmd: "ask" | "go", text}` (asking may add `mentions`), `composerItems` and `promptUsed`, and gets `{type: "ntp", tiles}` and `{type: "composerItems", …}`.
  Other web pages can only send what `ui/page-entry.js` posts (`"__agent_entry:"` + JSON: `sel`, `act`, `closed`), which is treated as untrusted: a pill's actions need its random token; and the agent page script's `{"type":"userInput"}`, which can only pause the agent in that page's own tab.
- **Split view:** a 4 DIP divider separates the two cards. Drag it to resize the panes or
  double-click it to make them equal. On Windows, the divider previews the width during
  the drag and the webviews resize on release. The right-hand tab's webview is moved
  into it (on Windows, its host window is reparented with `SetParent`), and back when the split ends. A split shows whenever one of its
  tabs is the active tab; a click into the other side makes that side active (`GotFocus`), and so
  does using its toolbar. Each card has its own toolbar; the inactive side's address is dimmed.
- **Card toolbars:** each card pane holds a toolbar webview along its top (40 DIP) and the tab's
  page below it, so the two never overlap. The second card's toolbar exists from the start and
  follows the split's right-hand tab even while the split isn't on screen, so it's drawn when a
  split shows.
- **Window frame**. On Windows, `WM_NCCALCSIZE` preserves native resizing, snapping and shadows.
  Drag the window from empty space in a toolbar or sidebar header. The minimize, restore and
  close buttons move from the rightmost toolbar into the agent header when the sidebar opens.
  macOS keeps its native window controls.
- **Page layout**. Both sidebars occupy the full window height. The host reserves their widths
  before dividing the remaining space between split tabs. Pages have a bottom gutter and an
  8 DIP inset on sides without a sidebar. Click-through overlays round the four outer corners of
  the page area below the toolbar. Both sides of a split meet the divider at square corners. Full screen removes the insets and corners.
- **No flicker:**
  - The UI webviews never stop rendering. A hidden webview drops its picture and shows an empty
    frame when it comes back, so a hidden sidebar is just moved off the left edge, and in full
    screen the card toolbars are just moved above their cards.
  - Switching tabs (or spaces), and closing or unloading the tab on screen: a tab webview that is
    shown again has no picture until its page draws. So the outgoing tab stays on screen, on top,
    and the incoming one is shown underneath it. The outgoing one is hidden (or closed) once the
    incoming page posts `__browser_frame_<n>` (three animation frames), or after 200 ms. This
    only applies where the incoming tab takes exactly the outgoing one's place (same card, same
    size). If the cards move meanwhile, the swap ends at once. On Windows each tab has its own
    host window inside its card pane, which is what lets the host choose which webview is on top.
    macOS doesn't do this, because tab pages there can't post the frame message.
  - The command bar is a separate popup window. When closed it is cloaked and parked off screen,
    still rendering. Chromium's native occlusion tracking may treat such a window as hidden and
    stop it drawing, so it is turned off (`--disable-features=CalculateNativeWinOcclusion`). This
    isn't confirmed for WebView2 yet: debug builds log when `present` never arrives. Its
    webview is always its full maximum height, so a longer result list never needs a new layout.
  - When the command bar opens, the host only reveals it after the page answers `present` (three
    animation frames after drawing what it was opened with). It never shows stale text.
  - The sidebar keeps its DOM across space switches: the space dots only move their `current`
    mark, and tabs fade in only when they open within the space shown, not when another space's
    list replaces it.
  - Panes move together in one `DeferWindowPos` batch, and window regions and webview bounds are
    only re-set when they change.
  - Hiding the sidebar widens the page first, while the card still clips it to its old size. A
    script asks the page to post `__browser_frame_<n>` three animation frames later, and only
    then does the card grow and the sidebar slide away. Without this, the strip that opens on the
    right flashed the webview's plain background for a frame or two. If the page doesn't answer
    within 150 ms, it goes ahead anyway.
  - Each tab's default background follows the color behind the page's right edge (read after
    load and before hiding the sidebar). So when the window is resized, the frame or two before
    the page redraws isn't a contrasting strip.
- **Sidebar toggle (Ctrl+S)** uses a timer to animate without blocking Windows input.
  When you hide the sidebar, the page expands underneath it as it slides away. When you
  show it, the page makes room as the sidebar slides in. Hovering at the edge uses the same animation.
  The button sits at the left end of the sidebar's top row while the sidebar is shown, and at
  the left end of the first card's toolbar while it's hidden: the same spot both times, so
  pressing it twice needs no mouse move. A slid-out sidebar shows its own button there too.
- **Command bar** is a top-level popup owned by the main window, so Windows gives it real rounded
  corners and a shadow. Losing activation (clicking the page, Alt+Tab) closes it. It only takes the
  foreground if the browser already has it.
- **UI edits don't need a rebuild:** `ui/` is served from the source folder in development. Press
  **Ctrl+Shift+F5** in the browser to reload the UI.
  - The colors in `theme.rs` must match the tokens in `ui/tokens.css` (`--strip`, `--page`, `--panel`, `--bar`).

### The agent

- **Where:** the **Agent** button (Ctrl+J / ⌘J) opens a full-height sidebar on the right.
  Drag its left edge to resize it, or double-click to restore the default width. Ask it there, from the command bar (type anything that isn't an address
  and pick "Ask the agent: …"), from the new tab page, or from a tab's right-click menu ("Ask the
  agent"), or from a page (below). With the panel closed, a small **dock** over the bottom of the page shows what it is
  doing, its questions, and a Stop button; it goes away a few seconds after the task ends.
- **What runs it:** the first time, the panel asks: your Anthropic key, your OpenAI key, or
  **Continue with ChatGPT** (Sign in with ChatGPT opens a tab the agent can't see or touch, and
  uses your Plus or Pro plan). Keys and sign-in tokens go only into Windows Credential Manager or
  the macOS Keychain, never into the profile's files or a web page. The panel shows only the
  last four characters. Settings (provider, model, effort, site permissions, connected servers)
  are in `agent.json` in the profile. The model and effort are picked under the message box.
  The sliders button at the left of that row opens **Agent settings**.
- **What it can do:** see your tabs and spaces; open, switch, close, pin, mute and move tabs;
  make, rename, recolor and delete spaces; split view; search history, bookmarks and the archive,
  and reopen archived tabs; go to addresses, back and forward; read a page (its text plus
  numbered elements), find on a page, click, hold and drag, right-click, type, choose options, press keys, scroll, wait, and
  take a screenshot (Windows); save what it made as a file, read files, attach files to a page's
  file input, and wait for a download (see Files below). Each step shows in the panel; steps that changed the
  browser have **Undo**. Steps fold into "N steps · S s" when a task ends. Every 100 steps of
  one message it asks whether to keep going ("Still working: 100 steps so far." Keep going /
  Stop here); it stops at 400, or when the same step gets the same result three times in a row.
  Stop (or Esc anywhere in the browser while it works) ends the task.
  If the connection drops or the provider is temporarily unavailable, the task retries the
  interrupted model request automatically while the browser stays open. The panel shows when
  it is reconnecting. Completed browser actions stay in the task, and Stop cancels retries.
  `act` runs up to 50 actions in order in one tab. A batch can mix element actions and
  coordinate pointer gestures, such as several strokes on the same canvas.
- **Long conversations** on OpenAI and ChatGPT roll older steps into a summary when the
  unsummarized history reaches about 80,000 estimated tokens. The same model gets a separate
  request without tools, which counts toward usage. It updates the previous summary with the
  goal, decisions, confirmed results, uncertainties and next steps. The agent keeps about
  20,000 recent tokens together, including tool calls and their results. The full transcript
  stays available, and saved chats include the summary for the next session. An incomplete or
  invalid summary leaves the previous one in place and the agent falls back to trimming large
  results. Anthropic handles compaction on the server.
- **How it acts on pages:** on Windows, clicks, pointer gestures, and key presses use WebView2
  input. The agent can aim at an element or use viewport coordinates for visual controls and
  canvases. On macOS input goes through the page script, including site-handled right-clicks.
  The triangular cursor stays visible while the agent works and glides to its next target. The cursor, reading sweep,
  and edge glow let clicks through and disappear for screenshots. Pages the agent reads are
  fenced as untrusted content in what the model sees.
- **Steering:** a message sent while it works goes with its next request; **Send now** (the menu
  next to Send, or Ctrl+Enter / ⌘Enter) changes course at once: the step in progress finishes (or
  is cut short if it only reads) and the rest of that turn is skipped. A click or typing in the
  tab it works in pauses it (scrolling, moving the mouse and selecting text don't), as does
  **Take over** in the panel's header or the dock; **Continue** / **Hand back** lets it go on from
  the page as it is, after it looks again. For a captcha, a sign-in or a code it asks you to do
  the step ("The agent needs you on …") and waits for **Done**; it never sees what you typed.
  **Move to background** in the task's title menu keeps the same task and page running while
  you browse in another tab. **Continue in background** on a paused task also resumes it.
- **Text aimed at the agent** (`src/agent/screen.rs`, the patterns in `ui/agent-page.js`): text
  a person can't see (transparent, off screen, tiny, the page's own colour) isn't read. Text,
  titles and addresses that look like instructions to an AI ("ignore previous instructions",
  fake system or user turns, encoded or look-alike text, fake captchas) are replaced before
  the model reads them, and the panel says "Ignored text on example.com…" with **Show**. This
  lowers the odds of a page steering the agent; the rules below are what hold.
- **When it asks first** (`src/agent/policy.rs`):
  - clicking or typing on a site with no level set: **Allow** (kept), **Only this task**, **Not
    now**, or under More **Never on example.com**;
  - every time for targets the page script marks as buying, paying, sending, deleting,
    submitting or signing in;
  - before going to an address it made up itself, unless it's a plain site address, a link it
    read on a page, or a site you named or allowed (an address can carry data out);
  - before anything that can't be undone (deleting a space);
  - before typing text it read on one site (or in your history or bookmarks) into another
    site, unless you wrote that text yourself.
  - before uploading a file to a site, once per site in each chat ("Upload cv.pdf to jobs.example.com?").
  Questions about sending or buying show what you asked for, and a warning if a page tried to
  give the agent instructions earlier in the task.
  It never types into password fields itself, and never touches the ChatGPT sign-in tab or the
  browser's own pages. Enter answers yes to a question, Esc no (Esc on "The agent needs you"
  stops it).
- **Sign-ins the agent can use** (**Agent settings**): logins you save for the agent (or import
  from the passwords file Edge or Chrome exports), with an optional authenticator setup key for
  6-digit codes, and cards. The agent fills them on that exact https site (`www.` too, not other
  subdomains or look-alikes) without ever seeing them; they stay in the system's credential
  store. Each asks every time unless you choose *Ask once per task* or *Always* (which need
  Windows Hello or Touch ID, and *Always* lapses after 30 days unused); a card asks every time.
  Read only and No access sites never get one. **Activity** lists every fill, refusal and no
  for 30 days. Existing sign-in assignments are preserved.
- **Site permissions** (**Agent settings**, or a tab's menu → Agent on this site): each site can be
  **Can act**, **Read only** or **No access** (never read, opened or acted on; its tabs' titles
  and paths aren't sent), or unset (ask). A site rule like `github.com` covers its subdomains;
  `http://…` or a port makes it exact. Three switches turn off history search, opening sites
  you didn't name, and clicking and typing anywhere.
- **Tools and connections** (**Agent settings**): MCP servers whose tools the agent can use next to
  the browser's own. A remote server is a URL (2026-07-28 or 2025 Streamable HTTP), signed in to
  in a sign-in tab (OAuth with PKCE) or with a pasted token; a local one is a command it starts
  (stdio), with environment values. Tokens and values go to the credential store. Each server
  and each tool has a switch. Tools a server marks read-only run on their own; others ask once
  per chat (**Allow for this chat**, **Just this once**, **No**); ones it marks destructive ask
  every time, and so does every tool of a server set to "Ask before every tool". A chat keeps
  the tools it started with (at most 80). Results are fenced as untrusted data.
- **Gmail and Calendar** (Tools and connections → Google → Connect): built in, through the
  user's own Google Cloud OAuth client ("Desktop app"; the setup links to each step). The agent
  then searches and reads mail, labels, archives or marks many emails in one call (each change
  has an Undo), writes drafts, and reads and changes calendar events. Sending a draft and
  changing events ask every time, naming who it reaches; deleting, trashing and marking spam
  aren't offered. Disconnecting revokes the sign-in at Google. Without it, working in Gmail's
  or Calendar's pages offers to connect.
- **Files** (`src/agent/files.rs`, `src/browser/files.rs`): the agent saves what it made
  (`save_file`: csv, md, txt, html or json, up to 10 MB) as new files in `Downloads/Agent/`; a
  name in use gets " (2)", nothing is overwritten, and CSV gets a UTF-8 BOM, RFC 4180 quoting and
  formula-looking cells made text. It reads (`read_file`) and uploads (`upload_file`) only its
  outputs, the downloads it caused in the chat, and folders you share from the chat menu (**Files
  the agent can use** → Add a folder…; kept as `sharedFolders` in `agent.json`). Paths are checked
  on the real (canonical) path, so `..` and links that lead out are refused. A chat's files show
  as chips under the steps that made them and in a strip above the message box ("2 files ·
  listings.csv · summary.md"), each with Open (documents and pictures only) and Show in folder.
  Clicking a file input never opens a picker: the page script stops it and tells the agent to use
  `upload_file`. On Windows a file goes into the input through the DevTools protocol
  (`DOM.setFileInputFiles`); on macOS the page script builds it from its bytes (up to 25 MB).
  Downloads in the tab the agent works in, while it works, are followed to the end
  (`wait_for_download`). `BROWSER_DOWNLOADS` overrides the Downloads folder (for tests).
- **Tasks and chats** open from the panel title. Hover over a task and click ×, or highlight
  it with the arrow keys and press Delete. Running tasks ask for confirmation before stopping
  and deleting. Long menus scroll inside the panel. Earlier shows 20 chats first, and **More…**
  moves to the first newly revealed chat. The **Cmd+T** or **Ctrl+T** tab picker also scrolls
  through all matching tabs in the current space. Type after @ to narrow the list.
  Chats are kept for 30 days by default, with options for 7 days, forever or no storage.
  They're saved in `chats/` in the profile (screenshots as files beside them,
  never keys or tokens), and the last one comes back after a restart. Choose **Resume** in the
  panel or compact dock to continue a stopped, partially completed or failed task from its saved
  conversation. If the browser closed mid-task, reopen the chat and choose **Resume**.
- **Memory:** short notes about you ("Prefers window seats.") and about you on a site, in
  Markdown in `memory/` in the profile (`user.md`, `sites/<host>.md`, and `log.jsonl` for Undo).
  A chat's first message carries them, never the system prompt; a site's notes also go with the
  first step on that site. After a task, a small request on the provider's cheapest model picks
  up anything new you said; it's screened in code (no secrets, numbers that look like accounts,
  cards or codes, emails, or 8+ characters copied from a page the task read) and shows as
  "Remembered: …" with **Undo**. "Remember that …" / "forget that …" works even with memory
  off. **Memory** in the chat menu lists every note to edit or delete, turns memory off, and
  forgets everything.
- **The composer:** `/` at the start runs a saved prompt (its `{blanks}` selected in turn; Tab
  moves on) or a command (`/new`); hover a message you sent to **Save as prompt**, and **Manage
  prompts** to rename, edit, copy as text, delete or paste one (`prompts.json` in the profile).
  `@` mentions a tab, a space or a bookmark: the agent gets its id, not a guess, and still reads
  a mentioned page through `read_page`. **Recent history** under the box sends the titles and
  addresses of pages from the last 7 days that match the message, for one message (or always:
  **Use recent history automatically** in **Agent settings**). The same `/` and `@` work in the
  command bar and on the new tab page. In **⌘T** (Windows **Ctrl+T**), type `@` at the start
  of a word or click **@** to tag one or more tabs. Pick a tab with Enter or Tab. While a tab
  is tagged, Enter starts a new task and **⌥Enter** (Windows **Alt+Enter**) runs it in the background.
- **Target tab:** create or assign a group from a sidebar tab's **Tab group** menu. In the Agent
  panel's **Tab** picker, select the tab for your message. The picker lists named groups and
  **No groups**. The selected tab can stay off screen as the agent works in it.
  Click a group name in the sidebar to collapse or expand its tabs. The count includes pinned
  and unpinned tabs. **Tab color** in a sidebar tab's menu sets its tint.
- **Routines** (the chat menu → **Routines**): a task the agent does on a schedule (once, every N
  minutes but at least 15, daily, weekdays, weekly) or when a page changes (checked in a hidden
  agent tab every 15 minutes or more, optionally only the part with some words), while the
  browser is open. Make one from **Repeat…** on a message you sent, **New routine…**, or by
  asking ("every weekday at 9, …"): the agent can only propose one in a card (**Create**,
  **Change**, **Cancel**). Each run is a background task in the routine's own chat with a clock
  in the task list; "Only when something's new" folds a run that found nothing into one line
  ("9:00 — nothing new") with no notification. A run gets only what you allowed already plus
  sites you allowed "Always for this routine"; anything else, a long run's check-in or text
  that looked like instructions to the agent waits as **Needs attention** (12 hours, then
  "Skipped: needed you"). A run missed while the browser was closed or asleep runs once.
  **Pause all routines** and **Start at login, hidden, so routines can run** are in the view
  (on Windows also in the notification-area icon's menu).
- **From a page:** select text and pause for a small pill above it: **Ask** (the selection
  becomes a quoted chip in the composer), **Summarise**, **Rewrite** (in a text field),
  **Translate** and **⋯** (**Explain**, **Don't show on this site**, **Don't show again**). The
  quick actions answer in a card under the pill from the provider's cheapest model, with no
  tools; **Continue in chat** carries on from there, and a rewrite can **Replace** the selected
  text (Ctrl+Z undoes it). Ctrl+Shift+J (⇧⌘J) asks about the selection without the pill. On
  Windows the page's right-click menu has **Ask the agent about this** (the selection, link,
  image or page). On a Gmail thread the toolbar shows **Handle this email**, which opens the
  agent with the thread as context and a few suggested prompts. A site set to No access gets
  neither, and nothing picked out of its pages (or its tabs' titles and addresses) is sent.
- **Voice:** hold Ctrl+Space (⌃Space on macOS) or the microphone button in the panel or the
  command bar to talk; let go and the words, shown as they're heard, are sent after 2 seconds
  (any key or a click in the box keeps them for editing). A click toggles listening on. While
  the agent works, saying "stop" stops it; approvals still need a key or a click. Speech is
  turned into text on this computer (SAPI's desktop recognizer on Windows, the Speech
  framework with on-device recognition on macOS); the microphone is the app's, never a web
  page's. **Agent settings** turns on **Read answers aloud** and off **Send after speaking**
  (`voice.json` in the profile).
- **Research** (**Agent settings**) applies to the next message. Review the plan and estimate, then
  start the read-only research in the background. The answer includes a cited table or document
  and lists sources it couldn't read. Tables can be saved as CSV.
- **Other apps** (off until turned on: **Agent settings** → **Let other apps use the browser…**): a
  coding agent or a script on this computer can use the browser, with the user's approval. Set
  one up with what the view shows, for example
  `claude mcp add browser -- "C:\path\to\browser.exe" --mcp` for Claude Code (Codex and
  Cursor get their config to copy). The first time an app calls, a card asks **Allow**,
  **Allow once** or **Don't allow** (its name is unverified: any program can give one; the card
  shows the program's path). An allowed app works as a background task named after it, in tabs
  of its own in the Agent group, with the same questions, Undo, Stop and Esc as the agent; one
  of the user's tabs only after **Share this tab**. It never gets `activate_tab`, uploads,
  memory, or other tasks' tabs. `browser --task "…" [--json] [--timeout 300]` hands a whole task
  to the agent and prints the answer (exit 0 done, 2 needs the user, 1 otherwise); `run_task`
  does the same over MCP. Apps reach the browser only over a named pipe (Unix socket on macOS)
  that only this user can open, never a network port; the list of apps is `clients.json`.

### Spaces, pinned tabs and the archive

- Each **space** has its own tabs, cookies and site storage. Moving a tab reloads its URL
  with the destination space's sign-ins. Searching open tabs and reopening a closed tab
  both stay in the current space. Bookmarks, history, downloads and the archive are shared.
- Select the space name at the top of the sidebar to switch spaces, create one, or rename
  or recolor the current space. Alt+1…9 also switches spaces. The trash icon beside each
  name asks for confirmation before moving that space's tabs, including pins, to the
  archive. Browser keeps at least one space.
- **Split** in a card toolbar or **Split view** in a tab's sidebar menu opens a searchable list
  of tabs in the same space. Choose a tab to display it beside the tab that opened the picker.
  Drag the divider to resize the panes or double-click it to make them equal. Browser remembers
  the split size when it restores the session. **Unsplit** is enabled when the tab is already split.
- **Pinned tabs** sit above **New tab**. The heading appears with the first pin. Drag a tab
  across the **New tab** row, use the pin button that shows
  when you hover a tab, or its right-click menu, to pin or unpin it. Pinning keeps the page it's on as the tab's own: closing a pinned tab (Ctrl+W)
  only unloads it, back to that page, and if you wander off, a button on the tab (and the menu)
  takes you back. "Pin this page instead" makes the current page its own.
- **Unpinned tabs** sit under **New tab** in a single list, newest at the top. Ones not on screen for 12 hours are
  archived (override with `BROWSER_ARCHIVE_SECS`), except tabs playing sound and the tab each
  space shows. The **Archive** button beside **New tab** archives all unpinned tabs in the space.
- The **archive** holds closed and archived tabs (the newest 500). The box button at the bottom of the
  sidebar searches it; Enter reopens one.

### Library

Open **Library** from the button at the bottom of the sidebar. Search bookmarks and
browsing history, check recent download status, and search **Saved passwords** by site or
username. The list shows account names and sites. Secrets stay in the system credential
store. For older imports or passwords from a deleted space, open **Unassigned** in the
destination space and choose **Assign to this space**.
Use **Delete** to remove a bookmark, history entry, saved password, or download record. To delete several
at once, check individual rows or use **Select page**, then choose **Delete selected**.
**Downloads → Open Downloads folder** opens the system folder where you can find files.

Every new address a tab shows is a visit. Ctrl+D (or the bookmark icon beside the omnibox) bookmarks the
page. As you type, the command bar lists open tabs in this space, then bookmarks and history.
Every word must appear in the title or address. Bookmarks, sites whose name starts with what you
typed, and pages you visit often and recently rank higher. History keeps 90 days (at most 10,000 pages).
Library records are kept in `library.json` in the profile folder. The browser queues deletions for
saving immediately and saves routine changes every 10 seconds and on exit.

### Session

Spaces, tabs (URL, title, favicon, space, pinned page, when last seen, profile), each space's shown tab and
profile for new tabs, saved profiles (id, name, colour, macOS data store id), the
split, the sidebar width and shown/hidden state, and the window's place are saved every 2 seconds
when they change (and on exit) to `session.json` in the profile folder. Sessions saved by earlier
builds with one list of tabs still load. If several spaces used the same profile in an
older session, the first keeps the existing sign-ins. The others start signed out with
their own persistent stores. Isolated spaces require macOS 14 or later or a current
WebView2 runtime on Windows.
If a session or library snapshot is damaged, Browser can restore the last usable backup and retain
the damaged file for recovery.
Tabs in temporary profiles aren't saved; a tab whose saved profile is gone isn't restored.
On Windows each saved profile's site data is in a WebView2 profile folder `p-<id>` in the profile folder;
temporary profiles (`t-<id>`) are InPrivate and kept in memory only. Restored tabs stay asleep,
with no webview, until you first open them. Command-line URLs open in the restored session. If Browser is
already open with the same profile directory, it opens those URLs in the running window.

The profile lives in `%LOCALAPPDATA%\Browser\User Data` on Windows and
`~/Library/Application Support/Browser/User Data` on macOS (override with `BROWSER_USER_DATA`).
A profile from the earlier `%LOCALAPPDATA%\Singularity` folder is moved there once, keeping logins.
On macOS that folder holds the session and the library; WebKit keeps cookies and site data in
its own store for the app (`~/Library/WebKit`), which `BROWSER_USER_DATA` doesn't move.

### Memory

- **Background tabs:** set to `MemoryUsageTargetLevel = Low` as soon as they're hidden.
- **Idle background tabs:** after 5 minutes they're frozen with `TrySuspend` and shown dimmed.
  Set the `BROWSER_SUSPEND_SECS` environment variable to change the delay. They wake
  instantly when selected.
- **Restored tabs** don't load at all until opened.
- **Minimizing:** hides the active webview, so nothing renders.

### Also

- Thin overlay scrollbars (Fluent style), password saving and form autofill.
- A speaker icon on tabs playing sound; click it to mute the tab.
- Hovering a tab shows its buttons: separate the split (for a tab in split view), pin or unpin,
  and close.
- Hover the omnibox to copy the page's link (the button at its right end).

### On macOS

The same sidebar, spaces, pinned and unpinned tabs, archive, split view, command bar, history,
bookmarks and session. What's different:

- **Window:** the native traffic lights sit at the top left of the sidebar (the card toolbar's
  window buttons are hidden) and hide with it; the sidebar's top row starts after them, so its
  button sits to their right. Drag the sidebar's top row (or empty space in a card's toolbar)
  to move the window.
- **The agent** works the same, except that it clicks, types and attaches files through the page
  script (WebKit has no DevTools protocol here) and takes no screenshots. ⌘J opens it; keys go in the Keychain.
- **Shortcuts are menu items** with ⌘ (see the table below), which also makes copy, paste,
  undo and select all work in pages. The sidebar's hints show ⌘ too.
- **Full screen** (⌃⌘F) fills the screen in place. The green button still gives macOS's own
  full screen, as a bigger window.
- **Engine:** pages render with WebKit, so sites behave as in Safari. Two-finger swipes go
  back and forward. Downloads go straight to ~/Downloads.
- **Not on macOS (WebKit doesn't offer them here):** freezing idle background tabs and memory
  targets (WebKit throttles hidden pages itself), the speaker icon and muting, saving passwords,
  and Ctrl+F / print / zoom shortcuts. A page's full screen video opens in WebKit's own full screen window.
- Favicons come from the page's `<link rel="icon">` (or `/favicon.ico`), read after each load.

## Shortcuts

| Windows | macOS | Action |
|---|---|---|
| Ctrl+T | ⌘T | Command bar: open what you type in a new tab |
| Ctrl+L, Alt+D, F6 | ⌘L | Command bar: edit the current page's address |
| Ctrl+Shift+C | ⇧⌘C | Copy the active tab's URL |
| Ctrl+Shift+T | ⇧⌘T | Reopen closed tab |
| Ctrl+W, Ctrl+F4 | ⌘W | Close tab (a pinned tab unloads) |
| Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PgDn / Ctrl+PgUp | ⌥⌘→ / ⌥⌘← | Next / previous tab in this space |
| Ctrl+1…8, Ctrl+9 | ⌘1…8, ⌘9 | Go to tab N / last tab in this space |
| Alt+1…9 | ⌃1…9 | Go to space N |
| Ctrl+D | ⌘D | Bookmark the page, or remove its bookmark |
| Ctrl+\ | ⌘\ | Split view with the tab used last before this one; again to separate |
| F5, Ctrl+R | ⌘R | Reload |
| Alt+Left / Alt+Right | ⌘[ / ⌘] | Back / forward |
| Ctrl+S | ⌘S | Hide / show the sidebar |
| Ctrl+, | ⌘, | Open Settings |
| Ctrl+J | ⌘J | Open / close the agent panel |
| Esc | Esc | While the agent works: stop it (or answer "no" to its question) |
| Ctrl+Enter | ⌘Enter | In the agent's message box while it works: Send now |
| Ctrl+Space (hold) | ⌃Space (hold) | Talk to the agent (into the command bar when it's open, else the panel) |
| F11 | ⌃⌘F | Full screen |
| Ctrl+F, Ctrl+P, Ctrl+plus/minus | | Find, print, zoom (built into WebView2; not on macOS yet) |
|  | ⌘Q, ⌘M, ⌘H | Quit, minimize, hide (macOS menus) |

In the command bar, the arrow keys pick a result (open tabs, bookmarks and history that match are
listed under what you typed), Enter opens it and Escape closes the bar. Clicking the omnibox in a card's toolbar opens it too.

Right-click a tab to pin or unpin it, open it in split view beside the current tab, move it to
another space, copy its link or close it. You can also middle-click a tab to close it, drag tabs up and down to reorder them,
double-click empty sidebar space to open a new tab, and drag the sidebar's right edge to
resize it. With the sidebar hidden, touch the window's left edge to slide it out.

## Tests

Every push to `main` and every pull request runs `.github/workflows/build.yml` on GitHub:
a release build and `cargo test` on Windows x64 and macOS Apple Silicon, side by side. Each
run keeps the installers and portable builds as downloadable artifacts. Once both
builds pass on `main`, the workflow publishes any new version from `Cargo.toml` as a GitHub
release with the Windows setup file, Mac disk image and update bundle, portable archives, and
SHA-256 checksums. Bump the package version in `Cargo.toml`
and update `Cargo.lock` together to publish a new release.

```powershell
node tests/address.test.js
cargo test                 # the MCP client's and Google connector's tests run fake servers with
                           # Node (tests/fixtures/mcp and google, on 127.0.0.1); skipped without Node
node browser-ui/node_modules/playwright-core/cli.js install --only-shell chromium webkit
node tests/ui.mjs          # UI messages, interactions and accessibility in headless Chromium
$env:BROWSER_ENGINE="webkit"; node tests/ui.mjs   # the same checks in WebKit
node tests/agent-page.mjs  # the agent's page script on test pages (BROWSER_ENGINE=webkit too)

# the agent against the real services, with the key or ChatGPT sign-in the browser saved
# (uses your key or plan; a provider with nothing saved is skipped)
cargo test live_ -- --ignored --nocapture --test-threads=1

# end-to-end (Windows): start the browser with a debug port and a throwaway profile, then run the suite
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222"
$env:BROWSER_USER_DATA="$env:TEMP\browser-test"
cargo run -- https://example.com
node tests/e2e.mjs        # in a second terminal
```

`node tests/browser-reliability.mjs <path-to-browser-executable>` checks session recovery and
URL forwarding with temporary profiles. On Windows it also checks Arc import, native popups,
and WebView2 process and renderer recovery.

For a Windows check that keeps Browser hidden, run
`node tests/browser-reliability.mjs <path-to-browser-executable> headless-tabs`.
It starts the packaged browser with `--background`, a temporary profile and 300 restored
tabs. It uses a local server to exercise split view, reopening a tab, stopping an unfinished
response, Back and Forward, archiving a whole space’s unpinned tabs and saving the session.

`ui.mjs` also checks the sidebar as it looks on macOS, and the macOS bridge (`ui/mac-host.js`)
driving the real sidebar and command bar pages. On a Mac, `cargo test` runs the macOS module's
tests too (menu shortcuts, serving `ui/`).

To check that the macOS code compiles from Windows (`rustup target add aarch64-apple-darwin`):
`cargo check --target aarch64-apple-darwin`. One dependency compiles a small Objective-C file
and needs a C compiler for the Mac target; for a check only, point `CC_aarch64_apple_darwin`
and `AR_aarch64_apple_darwin` at stand-ins that write empty files (nothing is linked).

`BROWSER_USER_DATA` keeps the test browser separate from a window you already have open.
Set `CDP_PORT` if you used another port, `BROWSER_PID` to the test browser's process id to
include the window-edge hover check, and `SKIP_FOCUS_STEALING=1` to skip the maximize and
fullscreen checks (they take focus and briefly cover the screen).

## Not built yet

- Extensions.
- The agent: MCP servers and other tools beyond the browser's own; screenshots on macOS (WebKit
  has no DevTools protocol here). Sign in with ChatGPT has been tested live (`live_` tests:
  every listed model, tool calls and screenshots, token refresh); the Anthropic API and an
  OpenAI key haven't, and the tools haven't run in a live window yet.
- Remaining Arc extras include folders, favorites shared by all spaces, and more than
  two tabs in a split.
- Windows 11 snap layouts when hovering the maximize button (needs native caption buttons).
- macOS: the missing pieces listed under "On macOS" above, and a live test pass on a Mac (the
  macOS code is compiled and its UI tested in WebKit, but hasn't been run on a Mac yet).
