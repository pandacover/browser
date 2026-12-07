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

- **Ask** opens the panel with the selection as a quoted chip in the composer ("“…first 60
  characters…”") and the cursor ready.
- **Summarise**, **Explain**, **Translate** (to the browser's language, or a picked one) answer
  in a small card under the pill, with **Copy** and **Continue in chat**. One model call, no
  tools.
- **Rewrite** (only when the selection is inside an editable field): shows the rewrite with
  **Replace**, **Copy**, **Shorter**, **More formal**. **Replace** puts it into the field, as
  the user's own edit (undoable with Ctrl+Z).
- The pill can be turned off: **⋯** → **Don't show on this site** / **Don't show again**.
  Ctrl+Shift+J on a selection does **Ask** without the pill.

### Right-click

The page's context menu (WebView2's and WebKit's own menu, extended) gets **Ask the agent about
this**, which works on the selection, the link, or the image under the pointer, and on the page
when there is nothing else.

### The page button

The card toolbar (`ui/toolbar.html`) gets a small agent button beside the address, shown on
pages where the agent has a site skill (05) or a connector (13) that knows the page: on a
Gmail thread it reads **Handle this email**, on a Slack message **Handle this message**,
otherwise just the agent icon. Clicking it opens the panel with the item as context and a few
suggested prompts as chips ("Draft a reply", "Label it", "Summarise the thread"). The site
skill's `page_kind` hook (05) decides what the item is.

### Existing entry points

Unchanged, but they share one path (below): the tab menu's **Ask the agent**, the command bar
and the new tab page all create the same kind of context chip.

## Design

### One context type

`agent_start(text, tab)` becomes `agent_start(text, context: Vec<Context>)` with:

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

The pill is drawn by the page script in its own shadow root, the same way the agent's pointer
is today (`pointerOverlay` in `ui/agent-page.js`: a closed shadow root with
`pointer-events: none` styles reset). The pill itself needs clicks, so it is the one overlay
element with `pointer-events: auto`, placed at `position: fixed` above the selection's
bounding rect and removed on scroll, Esc, or selection change.

- The page script reports the selection through `selectionchange` (debounced 400 ms) to the
  browser with the selection's text and rect; the browser decides whether to show the pill
  (site not opted out, not a password field, not the sign-in tab) and asks the page script to
  draw it.
- The page can see that the pill element exists (it's in the DOM), but not inside it; clicks
  on it go to the browser through the existing host message channel, never through the page.
- On pages where the page script isn't installed yet, nothing shows; installing it only to
  show a pill is fine (it's installed on agent use today).

### Quick actions

`Summarise`, `Explain`, `Translate`, `Rewrite` are one non-agent request each: the provider's
cheapest model, no tools, a fixed instruction, the selection fenced as data. They run on the
worker like any request and stream into the card. They're not added to the chat unless the
user presses **Continue in chat**, which starts a normal chat with the selection and the
answer.

### Context menu

- Windows: WebView2's `ContextMenuRequested` event (`ICoreWebView2_11`) — add a custom item
  with the context's kind and the selection/link/image data from the event args.
- macOS: wry exposes no context menu hook; use the page script's `contextmenu` listener to
  record what was under the pointer, and add the item through WebKit's
  `webView:contextMenu:` delegate if reachable through the existing objc2 code, otherwise
  ship macOS with the selection pill and the page button only.

### macOS

Selection pill and page button work the same (page script). Context menu as above.

## Safety

- Selected text is page content: fenced as data; instructions inside a selection are not
  followed (the system prompt rule already covers `<page>` blocks).
- **Replace** writes only into the field the selection came from, only when the user clicks
  it, and is the user's action (no per-site approval needed, since the agent isn't acting).
- No pill on password fields, payment fields (`sensitivity()` in the page script), the sign-in
  tab, or browser pages.
- Quick actions send the selection to the provider; the first use shows the same kind of
  notice as the agent's first task.

## Testing

- Unit: each `Context` builds the right fenced block; long selections are cut; links join
  `seen`.
- Headless (`tests/agent-page.mjs`): selecting text fires one debounced report with the right
  rect; the pill draws in a shadow root and survives page CSS; no pill on password fields.
- Headless (`tests/ui.mjs`): the quick-action card; Continue in chat; the composer's selection
  chip.

## Open questions

- Should the pill show by default, or only after the user enables it? Comet shows it on
  selection; it can annoy. Default on, with a one-click "Don't show again".
- Which language for Translate: the browser's UI language, or a remembered choice (17)?
