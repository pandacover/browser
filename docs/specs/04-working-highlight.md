# 04. Working highlight

Status: Proposed · Phase 1 · Size M · Depends on: none

## Problem

While the agent acts, it draws a cursor on the page. A gradient arrow with a label slides to the
point it's about to click (`pointer` in `ui/agent-page.js`, called from `touch_run` in
`src/browser/tools.rs` with the target's centre `x, y` and `click`).

A cursor imitates a person, but it says little:

- **It doesn't show what's being acted on.** It shows a point, not the element: which row,
  which field, how big the button is.
- **Typing, reading and key presses show nothing.** `touch_run` skips the pointer for
  `press_key`; `read_page` has no visual at all.
- **It can't show several items.** In a batch (03) a cursor jumping around is noise.
- **It's frozen in place.** It's positioned once from coordinates. If the page scrolls or the
  element moves (a sticky header, a re-render), it points at the wrong thing.

The user asked for the thing the agent is working on to be highlighted instead.

## What others do

- **Comet:** reviewers describe a blue outline or tint on the tab being controlled (DataCamp,
  Jul 2025; the MIT AI Agent Index), and "visual indicators and animations" for clicks and form
  fills (TestingCatalog, May 2025). An overlay blocks the user's input during a task
  (TestingCatalog, Jun 2025). None of this is officially documented, and the colour and
  behaviour vary by date.
- **Aside:** draws an agent cursor in live tab previews, plus an "active page highlight" (docs,
  one line). Highlighting individual elements isn't documented.

Neither highlights the element itself. That's this spec.

## Goal

- A ring around the element the agent is acting on, with a short label of what it's doing.
- The ring follows the element while it moves, and slides from one target to the next.
- Distinct looks for click, type, choose, key, read, find and batch progress.
- A quiet edge glow on the page while the agent is working in that tab.
- It never blocks, covers or changes the page, and the model never sees it.

## Non-goals

- Pausing when the user touches the tab, and taking over (07). This spec only gives that a
  "Paused" look.
- Live previews of background tabs (08).

## What the user sees

- **Edge glow:** while the agent works in a tab, the page area gets a soft 2 px gradient glow
  along its inner edges (the same violet-to-blue as today's pointer). The toolbar's progress
  line and the sidebar's "Agent · …" row stay as they are.
- **Click:** a rounded ring appears around the target, 4 px outside its box, with a faint tint
  (8%). A label sits on the ring's top-left edge: "Clicking · Label as". On the click, the ring
  pulses once (a quick inset shadow; it doesn't change the ring's size).
- **Type:** the ring sits on the field with "Typing · Search mail". A thin bar along the ring's
  bottom edge fills while the text goes in.
- **Choose:** "Choosing · Newest first". **Key:** "Pressing Enter" on the focused element, or
  on the page edge if there's none.
- **Reading:** a soft light band sweeps down the visible page once (≈ 600 ms), with "Reading"
  in a small label at the top. For `find`, matching elements get a faint outline for 1.2 s (at
  most 20).
- **Batch (03):** the ring moves item to item with "Ticking · 7 of 24". Finished items keep a
  small ✓ badge at their top-left corner until the batch ends, so progress is visible down the
  list.
- **Failure:** the ring turns amber with a short shake and "Couldn't click", then fades.
- **Idle:** with no new action for 1.5 s the ring fades out. The edge glow stays until the task
  ends.
- **Paused (07):** "Paused · you're using this tab". The ring dims and the glow goes grey.

Between targets the ring slides, moving position and size over 280 ms. If the next target is
more than a viewport away, it fades out and in instead of sliding across the page.

## Design

### Who draws the edge glow: the page overlay

The page is a native webview that fills its card. The browser could draw a frame around it in
two ways: a margin in the card layout, which costs page space and moves the page when the agent
starts and stops, or another window layered over the page. Layering another window over
WebView2 is what the dock does, and it brings z-order and click-through issues on Windows.

The overlay this script already puts in the page (a fixed host with a closed shadow root,
`pointer-events: none`, `z-index: 2147483647`) can draw an inset glow at no layout cost.

The page draws it, therefore, and the chrome keeps its existing signals for pages where the
script can't run (the browser's own pages, PDFs, pages still loading):

- the toolbar's `running` progress line (`ui/toolbar.css`, `body.running #progress`)
- the sidebar row from `agent_tab_marker`.

The glow is turned on by the first page action in a tab and is drawn again after a navigation
at the next page action's `Load` stage.

### Page script API

The pointer gives way to a highlight. In `ui/agent-page.js`:

- `highlight({ ref, mode, label, detail, progress, keepDone })`:
  - `mode` is one of `click | type | choose | key | fail | paused`
  - `label` is the verb ("Clicking"); the page adds " · " and then `progress` ("7 of 24"),
    else `detail` (the option for `choose`), else the element's accessible name, each cut to
    40 characters. Rust never sends what's being typed.
  - `progress` is `{ i, n }` for batches; `keepDone` gives the item a ✓ badge when it's done.
    Badges stay until a highlight without `keepDone` (the batch is over) or `highlightHide`.
  - `key` without a ref rings the focused element, or the page edge if nothing is focused.
  - `{ mode: "paused" }` without a ref dims whatever is showing (07).
  - it resolves the element by ref and draws the ring, so Rust no longer passes coordinates. An
    unknown ref fails with the usual "no longer on the page" error.
- `highlightDone({ ok })`: success keeps the ring until 1.5 s without a new step (so the next
  one slides); failure shows the `fail` look ("Couldn't click", "Couldn't type") first. With no
  step showing it does nothing.
- `sweep({ label })`: the reading band. `flash({ refs })` gives `find`'s brief outlines and
  returns how many it drew.
- `glow({ on, paused })`: the edge glow.
- `highlightHide()`: removes everything (replaces `pointerHide`). `highlightHide({ forShot:
  true })` hides it all at once and keeps the state, until `highlightRestore()`.

The ring follows its element. While shown, a `requestAnimationFrame` loop reads
`getBoundingClientRect()` (plus `frameOffset` for same-origin frames, as `aim` does) and moves
the ring with `transform`. It only writes when the rect changed. The loop stops when the ring
is hidden, and it's never left running with no ring. Sticky and fixed elements are handled for
free, since the rect is in viewport coordinates. If the element leaves the viewport, the ring
clips to the nearest edge with a small arrow.

Ring geometry:

- `border-radius` is the element's own computed radius plus 4 px, capped at 14 px. Tiny targets
  (under 16 px) get a 24 px minimum ring centred on them.
- The border is 2 px in the accent gradient (a masked `::before`, so the inside keeps only the
  tint), with a 1.5 px white outer stroke and the pointer's current drop shadows. That reads on both light and dark pages, as the current pointer does.
- The label pill reuses `.tag` styles. It flips below the ring near the top edge, and right
  near the right edge (the existing `flip` logic).

### What stays from the pointer code

The host element, the closed shadow root, the constructed stylesheet (it gets past a page's
style CSP), `HOST_STYLE`, the exclusion from `collect`, and `aria-hidden`.

The SVG arrow and its gradient definition go.

### Never in the way, never seen by the model

- The host is `pointer-events: none`, so `elementFromPoint` and real clicks pass through it.
  That's also why `hitTest` (the `obscured` check) isn't fooled. Keep a test for it.
- The tint is at most 8%, and nothing covers the element opaquely.
- Screenshots hide it: `Act::Screenshot` reads the viewport size, calls `highlightHide({forShot:
  true})` and waits for its result (a new `Stage::Hide`), captures, then sends
  `highlightRestore`. If hiding fails, the screenshot still goes ahead. The model sees the page as
  it is.
- `collect` already skips the host (`pointerUi.host`). That's renamed to `overlayUi.host`.

### Rust

In `src/browser/tools.rs`:

- In `touch_run`, the `pointer` eval becomes `highlight(highlight_args(name, input))`: the
  verb as `label`, plus the option as `detail` for `select_option`. Not `phrases(...).0`: that
  holds the typed text ("Typing “…”"), which mustn't be drawn into the page. That happens for
  `press_key` too ("Pressing Enter"), on the focused element.
- `touch_done` sends `highlightDone({ok:true})`; `op_fail` with an op in a tab sends
  `{ok:false}`.
- `Act::Read` sends `sweep` before `snapshot`, and `Act::Find` sends `flash` with the found refs
  after.
- `start_act` sends `glow({on:true})` once per page (`AgentUi::glow_tab`, cleared when that
  tab starts a navigation), and clears the ring and glow from the tab it was in before.
  `finish_run` (and so `stop_agent`) calls `hide_highlight(tab)` (renamed from
  `hide_pointer`), which clears ring and glow.
- Batches (03) pass `progress` and get ✓ badges through `highlight({mode:"click", progress,
  keepDone:true})`. The badges clear on `highlightHide`.

Every one of these is fire-and-forget (`view.eval`, no request id), as the pointer is today. A
failure to draw never fails an action.

### Motion

- `prefers-reduced-motion: reduce`: no sliding (the ring jumps with a 120 ms fade), no pulse,
  no shake, and the sweep becomes a 400 ms static tint.
- Durations: slide 280 ms `cubic-bezier(0.2, 0.8, 0.2, 1)`; pulse 300 ms; fade 200 ms.

### Cleanup

- A navigation drops the overlay with the old document.
- A 4 s safety timeout hides the ring if Rust stops sending (a crash, a lost tab). The glow
  times out after 30 s without any agent call, and comes back with the next one. Batch badges
  go then too, so the frame loop that keeps them on their items can't run on. A paused ring
  and a paused glow (07) don't time out: Rust makes no calls while paused.
- Switching the agent to another tab clears the old tab's ring and glow.

### macOS

All page script, so it's the same in WebKit. Screenshots don't exist there, so there's nothing
to hide.

## Safety

- The overlay is the browser's own drawing inside the page's DOM. A page can find and remove
  it (it's in the DOM, even if the shadow root is closed), and that's harmless.
- A page can't fake it to the user in a way that matters, since it never asks for anything.
- Approvals stay in the panel and the dock, never in the page.
- Labels show the target's accessible name, which comes from the page. They're shortened (40
  characters) and set as `textContent`, never HTML.

## Testing

- `tests/agent-page.mjs` (Chromium and WebKit):
  - `elementFromPoint` returns the same element with and without the overlay
  - the overlay isn't in `snapshot` text or elements
  - the ring follows a target inside a scrolling box and a `position: fixed` header
  - the ring survives a page stylesheet with `* { all: unset !important }`
  - reduced motion turns off transitions
  - the screenshot hide and restore order
  - batch badges clear on `highlightHide`.
- Headless screenshots of each mode, light and dark fixture pages, saved for review. No visible
  window.
- Rust: `touch_run` sends `highlight` for every touch kind, including keys (tested through
  `highlight_args`, since `Browser` needs a native window and can't be built in a unit test);
  `find`'s outlines get at most 20 refs (`found_refs`).

## Open questions

- Should the edge glow also show on the dock while the panel is closed? It's already there in
  the dock's own design.
- Should finished batch badges stay on screen until the user scrolls? (This spec says they
  clear when the batch ends.)
