# 22. Starting from a page

Status: Proposed · Phase 5 · Size M · Depends on: none

## Problem

To hand something on a page to the agent, the user has to describe it: "the email from Dana
about the invoice", "this paragraph", "the third comment". The agent then has to find it again
by reading the page. Today's ways in are:

- the panel's composer (Ctrl+J), which adds the current tab as context (`agent_start` in
  `src/browser/agent_run.rs`);
- the command bar's "Ask the agent: …" row (`ui/command.js`, `{cmd: "ask"}`);
- the new tab page's ask box (`ui/newtab.html`);
- the tab menu's **Ask the agent** (`ui/chrome.js` → `askAboutTab` → `ask_about_tab`), which
  opens the panel with that tab as context.

None of them can point at a part of a page.

## What others do

- **Aside** (its own docs): "Handle with Aside" on a Gmail thread or Slack message starts a
  task about that item; a floating mini popup; "Appshot" window capture on macOS.
- **Comet** (Perplexity help centre, "Inline Assistant"): select text or an input field for
  summarise, fact-check, rewrite, translate, "Help me draft" and insert into the field.

## Goal

- Point at a selection, a link, an image or a whole page and start a task about it, with that
  exact thing as context.
- Quick one-shot actions on selected text (summarise, rewrite, translate, explain) without a
  full task.
- No buttons injected into sites' own layouts.

## Non-goals

- Injecting "Handle with agent" buttons into Gmail's or Slack's DOM. It breaks when the sites
  change, sits inside the site's own UI where the site's scripts can see and click it, and has
  to be rebuilt per site. A toolbar button that understands the current page does the same job
  (below).
- Writing into fields without the user confirming (rewrite results are offered, not applied).

## What the user sees

### Selecting text

Selecting text on a page and pausing shows a small pill above the selection (not inside the
page's layout; see Design): **Ask** · **Summarise** · **Rewrite** · **Translate** · **⋯**

- **Ask** opens the panel with the selection as a quoted chip in the composer's context row
  ("“…first 60 characters…”", removable) and the cursor ready.
- **Summarise**, **Explain**, **Translate** (to the page's `navigator.language`; into English
  if the text is already in it) answer in a small card under the pill, with **Copy** and
  **Continue in chat**. One model call, no tools.
- **Rewrite** (only when the selection is inside an editable field): shows the rewrite with
  **Replace**, **Copy**, **Shorter**, **More formal** (those two rework the last rewrite).
  **Replace** puts it into the field, as the user's own edit (undoable with Ctrl+Z), and only if
  the selected text is still there.
- The pill can be turned off: **⋯** → **Don't show on this site** / **Don't show again**.
  Ctrl+Shift+J (⇧⌘J, a menu item on macOS) on a selection does **Ask** without the pill; with
  nothing selected it opens the panel about the page.

### Right-click

On Windows the page's context menu (WebView2's own, extended) gets **Ask the agent about this**
at the top, which works on the selection, the link, or the image under the pointer, and on the
page when there is nothing else. macOS has no such item (see Context menu).

### The page button

The card toolbar (`ui/toolbar.html`) gets a small agent button beside the address, shown on
pages where the agent has a site skill (05) or a connector (13) that knows the page: on a
Gmail thread it reads **Handle this email**, on a Slack message **Handle this message**,
otherwise just the agent icon. Clicking it opens the panel with the item as context and a few
suggested prompts as chips ("Draft a reply", "Label it", "Summarise the thread"); a chip sends
its prompt. The site skill's `page_kind` hook (05) decides what the item is.

Built now: `page_kind(url, title) -> Option<PageItem { kind, label, title, prompts }>` in
`src/browser/page_kind.rs` is the interface 05 replaces. Until then it knows Gmail by its
addresses only: a thread (`#inbox/<id>`, `#label/…/<id>`, `#search/…/<id>`) is an
"email thread" titled with the subject from the page title; the rest of Gmail shows the icon
only (the page as context, with "Triage my inbox" and "Summarise my unread email"); other
sites, Slack included, get no button yet. The toolbar state carries `pageItem: {label}` or
null, and the button sends `pageItem`.

### Existing entry points

Unchanged, but they share one path (below): the tab menu's **Ask the agent**, the command bar
and the new tab page all create the same kind of context chip.

## Design

### One context type

`agent_start(text, tab)` becomes `agent_start(text, tab, context: Vec<Context>, history)` (`tab` is
still the tab asked from, where the agent starts; `history` is 18's opt-in) with:

```rust
pub enum Context {
    Tab { id: TabId },
    Selection { tab: TabId, text: String, near: Option<String> },   // `near` = the element's ref
    Link { tab: TabId, url: String, text: String },
    Image { tab: TabId, src: String, alt: String },
    Item { tab: TabId, kind: String, title: String, ref_: Option<String> }, // from a site skill
    Space { id: SpaceId },                    // 18's @ mentions
    Bookmark { url: String, title: String },  // 18's @ mentions
}
```

Each becomes a fenced block appended to the user's message, built with `agent::page_block`
(selection text is page content, so it's data, not instructions). A selection over 4,000
characters is cut with "(selection cut; read_page has the rest)". A `Link` adds its URL to
`Grants::seen` so opening it doesn't ask.

### The selection pill

The pill is drawn by its own page script, `ui/page-entry.js` (kept apart from the agent's
`ui/agent-page.js`, installed the same way: `__ENTRY__` replaced by a random name), in its
own shadow root, the same way the agent's pointer is today (`pointerOverlay` in `ui/agent-page.js`: a closed shadow root with
`pointer-events: none` styles reset). The pill itself needs clicks, so it is the one overlay
element with `pointer-events: auto`, placed at `position: fixed` above the selection's
bounding rect and removed on scroll, Esc, or selection change.

- The page script reports the selection through `selectionchange` (and `select`, for text
  fields; debounced 400 ms) to the browser: `"__agent_entry:" + {t: "sel", seq, text, rect,
  editable, lang, cut}` through the host channel (`chrome.webview` on Windows, `window.ipc` on
  macOS), and `{t: "sel", seq, text: ""}` once it's gone. Selections in same-origin frames
  count (the rect is moved by the frame's offset); text is cut at 20,000 characters (`cut`);
  whitespace, password and payment fields and selections in the pill itself report nothing.
  The browser decides whether to show the pill (the active tab, a web page, site not opted out,
  not off, not the sign-in tab) and calls `pill({token, seq})` with a random token; a report
  that's been overtaken (an older `seq`) draws nothing.
- Clicks post `{t: "act", token, act}` (only `isTrusted` clicks; Esc and scrolling post
  `{t: "closed", token}`); the browser acts only on the current pill's token. The quick
  action's answer streams into `card({token, title, text, done, error, note, rewrite})`.
- The selection's element ref (`near`) is left out: refs belong to the agent's page script,
  which may not be installed.
- The page can see that the pill element exists (it's in the DOM), but not inside it; clicks
  on it go to the browser through the existing host message channel, never through the page.
- It's installed on every http(s) page once it loads, unless the pill is off there (on pages
  where it isn't installed, nothing shows). Ctrl+Shift+J installs it when it asks for the
  selection (`current()`).

### Quick actions

`Summarise`, `Explain`, `Translate`, `Rewrite` are one non-agent request each
(`src/agent/quick.rs`): the provider's cheapest model (Haiku 5.5 for Anthropic; for OpenAI a
"mini" model if the key's or plan's list has one, else the chosen model, since today's lists
have none), no tools, low effort, a short fixed system prompt and instruction, the selection
fenced as data. They run on the worker like any request, numbered apart from the agent's runs,
and stream into the card; one at a time, at most 8 per pill. They're not added to the chat
unless the user presses **Continue in chat**, which starts a new chat (the user row says what
was asked, with the selection's chip; then the answer, replayed to the model as a text-only
assistant turn). While the agent is working it attaches the selection instead.

### Context menu

- Windows: WebView2's `ContextMenuRequested` event (`ICoreWebView2_11`) — add a custom item
  (`ICoreWebView2Environment9::CreateContextMenuItem`) with the context's kind and the
  selection/link/image data from the event args, at the top with a separator, on http(s) pages
  only. WebView2 gives no image alt text, so an image's block says "no description".
- macOS: wry exposes no context menu hook; use the page script's `contextmenu` listener to
  record what was under the pointer, and add the item through WebKit's
  `webView:contextMenu:` delegate if reachable through the existing objc2 code, otherwise
  ship macOS with the selection pill and the page button only. Shipped: the latter. WKWebView
  on macOS has no context-menu delegate (the menu is changed by overriding
  `willOpenMenu:withEvent:` in wry's own WKWebView subclass, which would mean swizzling it);
  instead the View menu has **Ask the Agent About the Selection** (⇧⌘J).

### macOS

Selection pill and page button work the same (page script, through `window.ipc`). Context
menu as above.

## Safety

- Selected text is page content: fenced as data; instructions inside a selection are not
  followed (the system prompt rule already covers `<page>` blocks).
- **Replace** writes only into the field the selection came from, only when the user clicks
  it, and is the user's action (no per-site approval needed, since the agent isn't acting).
- No pill on password fields, payment fields (`sensitivity()` in the page script), the sign-in
  tab, or browser pages.
- Quick actions send the selection to the provider; the first use per provider shows the same
  kind of notice as the agent's first task, in the card (`quickTold` in `agent.json`).
- Everything `ui/page-entry.js` posts can be posted by the page itself, so it's untrusted: a
  pill's actions need its token, reports from background tabs are ignored, and a page faking
  them gets no more than a user's click would (its own text sent to a quick action, a chip in
  the composer; nothing goes to the agent without the user sending it). The closed shadow root
  keeps ordinary page scripts out, but a page that patched `attachShadow` before the script
  ran could read the card (its own text and an answer about it).

## Testing

- Unit: each `Context` builds the right fenced block; long selections are cut; links join
  `seen`; quick bodies have no tools and fence the selection; `page_kind` on Gmail URLs.
- Headless (`tests/agent-page.mjs`): selecting text fires one debounced report with the right
  rect; the pill draws in a shadow root and survives page CSS; no pill on password fields.
- Headless (`tests/agent-page.mjs`, `entry:` checks): the card streams and its buttons
  (Copy, Continue in chat, Replace with undo), the ⋯ menu, Esc and scrolling, text fields and
  frames, a `user-select: none` page, `window.ipc`, a strict CSP page.
- Headless (`tests/ui.mjs`): Continue in chat's transcript; the composer's selection chip; the
  page button; suggested prompt chips.
- Live: `cargo test live_quick -- --ignored` sends a quick action and continues it in chat.

## Open questions

- Should the pill show by default, or only after the user enables it? Comet shows it on
  selection; it can annoy. Default on, with a one-click "Don't show again".
- Which language for Translate: the browser's UI language, or a remembered choice (17)?
