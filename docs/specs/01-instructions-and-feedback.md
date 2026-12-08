# 01. Instructions and action feedback

Status: Proposed · Phase 1 · Size S · Depends on: none

## Problem

Asked to put recent emails under their Gmail labels, the agent worked one email at a time:
click, read the whole page, click, read the whole page. Two things in our code push it there.

1. **The system prompt tells it to re-read after every click.** `system_prompt` in
   `src/agent/mod.rs` says: "Element refs go stale when a page changes; read it again after
   navigating or clicking." That isn't true. `ui/agent-page.js` remembers elements through a
   `WeakMap` and `WeakRef`s and installs itself once per document, so a ref keeps working for as
   long as its element is in the page. Refs only die when the page navigates (a new document),
   when the site removes the element, or when the ref table passes `MAX_REFS` (5000) and the
   oldest are pruned.
2. **An action's result says almost nothing.** `touch_done` in `src/browser/tools.rs` returns
   "Clicked “Archive”." and, after the `SETTLE` wait (700 ms, up to `SETTLE_MAX` 10 s), maybe
   "The tab is now on …". The model can't tell whether the row went away, a dialog opened, a
   "Conversation archived" toast appeared or nothing happened, so reading the page again is
   the only safe move. Each `read_page` is up to 12,000 characters of text plus 250 element
   lines, sent again with every later request.

There's also nothing in the prompt about using a site's own bulk features, so "label 40
emails" becomes 40 separate tasks.

When a ref really is gone, the error is "That element is no longer on the page. Read the page
again." That costs a full read to find a button that is usually still there under a new ref
(sites re-render rows all the time).

## What others do

- **Aside** reads pages from a reduced accessibility snapshot with ref IDs and gets "async
  signals" back after acting (popup opened, download started, tab closed) from its CDP layer.
  Its changelog claims "Tasks finish in fewer turns" (Dec 5) and "Long tasks use about half as
  many tokens" (Oct 21). Company docs and blog only.
- **Comet** reads the accessibility tree and acts by ref or coordinates (Zenity's reverse
  engineering, Feb 2026). Reviewers saw it open emails "one by one very slowly" and spend a
  minute unselecting emails in Gmail (Creator Economy, Nov 2025; MakeUseOf, Dec 2025). Neither
  product documents an action-result diff.

## Goal

- The agent stops re-reading after every action.
- Every page action tells the model what changed, in a few hundred characters.
- A lost ref comes back with the likely replacement, without a re-read.
- For tasks over many items, the agent first looks for the site's own bulk path.

## Non-goals

- New tools for acting on many elements (03) or reading long lists (02).
- Site-specific advice (05).

## What the user sees

Fewer "Reading “Inbox”" steps between actions, and tasks finish sooner. Nothing else changes
on screen.

## Design

### System prompt

In `system_prompt` (`src/agent/mod.rs`), replace the "Look before you act" bullet with:

```
- Look before you act: get_browser_state for tabs and spaces, read_page or find for a page.
  Refs stay valid while their element is on the page. After an action, its result says what
  changed; read the page again only when you need something the result doesn't show, after
  the tab goes to a new page, or when a tool says an element is gone.
- For many items (emails, rows, files), first look for the site's own way to do them together:
  search or filter down to the set, select all, then one bulk action (label, archive, move,
  delete). Do items one at a time only when the site has no bulk way. Say your plan in a line
  before you start.
```

The system prompt never changes within a conversation (prompt caching, preserved thinking), so
the new text applies to new chats only. That's fine.

### What changed: the page side

Add two entry points to `ui/agent-page.js`:

- `watch({ ref })`: called right before an action. Rust doesn't call it as a separate eval: it
  passes `watch: true` to `locate` (or `focusEditable` for a key), which takes the baseline in
  the same call that finds the target and returns its `token`, so the baseline can't land after
  a DevTools click. A new watch replaces the old one, and one left unread stops after two
  minutes. It records a baseline and
  starts a `MutationObserver` on the document (subtree, childList, attributes limited to
  `aria-checked`, `checked`, `aria-selected`, `aria-expanded`, `aria-pressed`, `disabled`,
  `open`, `hidden`, `value`). The baseline is:
  - URL and title
  - open dialogs (`dialog[open]`, `[role=dialog]`, `[role=alertdialog]`)
  - the text of live regions (`[role=status]`, `[role=alert]`, `[aria-live]`)
  - the target's description (from `describe`)
  - the target's row (closest `tr`, `[role=row]`, `li`, `[role=listitem]`, `[role=option]`,
    `article`) and its parent list's child count
  - the focused element
  - the number of checked checkboxes in the page.

  It returns `{ok, token}`.
- `changes({ token })`: called once the action settles. It disconnects the observer and
  compares against the baseline. It returns at most 8 items, in this order of importance:

```json
{ "ok": true,
  "url": "https://…" , "title": "…",
  "dialog": { "name": "Label as", "controls": [{ "ref": "e812", "role": "textbox", "name": "Search labels" }] },
  "message": { "text": "Conversation archived.", "controls": [{ "ref": "e815", "role": "button", "name": "Undo" }] },
  "target": { "gone": false, "checked": true, "expanded": null, "value": null },
  "list": { "removed": 1, "added": 0, "removedText": ["Weekly digest · …"] },
  "checkedCount": { "before": 3, "after": 4 },
  "focus": { "ref": "e820", "role": "textbox", "name": "To" },
  "quiet": false }
```

`target` lists only what changed (and `gone`). The result also carries `mutations` (records
counted), `capped` (the detail cap was hit), `dialogClosed` (the name of a dialog that closed),
and `heading` (the first heading) when the URL changed. A token that isn't the current watch's
(the tab loaded a new document, or the watch was used up) gives `{fresh: true, url, title,
heading}`. Rows count as removed or added when a row-like node (the selector above) leaves or
joins the page; a row re-rendered as new nodes with the same text counts as neither.

`quiet: true` means nothing observable changed. That's worth telling the model too ("Nothing
on the page changed"), since it usually means the click missed.

The observer counts at most 2,000 mutation records and then stops recording details (it keeps
counting), so a page that re-renders constantly can't make the call slow. Every string goes
through `cut` like the rest of the script. Elements in the result get refs through `refFor`,
so the model can act on a new dialog's buttons without reading.

### What changed: the Rust side

In `src/browser/tools.rs`:

- `locate` / `focusEditable` start the watch (above); `Settle` carries its `token`.
- The `Stage::Settle` branch of `advance`, and the non-settling `touch_done` path, call
  `changes` in a new `Stage::Changes { summary, url, detail }`, matched like other script
  results. Its result goes to `describe_changes(v, before_url, &mut seen)`, a free function so
  it's unit-tested. If the page doesn't answer (an error, or the script timeout), the action
  still happened: the result is the action's own summary plus whether the tab's URL changed.
- `describe_changes` writes plain sentences under 600 characters, for example:

```
Clicked “Archive”. Changed: 1 row left the list (“Weekly digest · …”). A message appeared:
“Conversation archived.” (e815 button “Undo”). Still on the same page.
```

  Links in the summary go into `grants.seen`, as `element_line` does. The summary is page data,
  so it goes inside the same `<page>` fencing (`agent::page_block`) as reads.
- If the URL changed, the summary gives the new URL, the title and the first heading, and says
  "This is a new page; read it before acting on it." Refs from the old page are dead.

### A lost ref

`describe` (and `brief`, for elements named in results) stores a short fingerprint per ref
(role, name, the row's text) in a bounded map next to `byRef`; `refFor` itself doesn't know the
name. When `lookup` misses, `target` searches the current page for elements with the same role
and name, and, if the old element was in a row, the same row text: another row's "Archive" is
a different button, so a deleted row gives no candidates. A hidden target looks for a visible
twin the same way. It fails with:

```json
{ "ok": false, "error": "That element is no longer on the page.",
  "candidates": [{ "ref": "e921", "role": "button", "name": "Archive", "row": "Weekly digest · …" }] }
```

Rust formats this as: "That element is no longer on the page. The same “Archive” button is now
e921." There are at most 3 candidates, and none when the page navigated. The agent never
retries on a candidate by itself: the user's approval was for a target, and the model should
confirm it's the same one.

Update `ERR.gone` and `ERR.notVisible` so they stop saying "Read the page again" when
candidates came back.

### macOS

Everything here is in the page script and runs the same on WebKit. Clicks there already go
through the page script instead of DevTools input; the watch/changes pair wraps both the same
way.

## Safety

- The summary is page content: fenced, with its links added to the `seen` set exactly as
  `read_page` does, so `policy::check_navigate` treats them the same.
- Password and payment fields: `changes` reports focus and values through `describe`, which
  already hides those values (`hidesValue`).
- The bulk-path instruction doesn't loosen any rule. Bulk delete or send still hits the
  sensitive-word ask in `policy::check_page`.

## Testing

- `tests/agent-page.mjs` (Chromium and WebKit) fixtures:
  - a list where a click removes a row and shows a `role=status` toast
  - a button that opens a dialog
  - a checkbox
  - a click that does nothing (`quiet`)
  - a row re-rendered with new nodes (the stale ref returns a candidate with the same name)
  - a page with 10,000 mutations (still under 50 ms, record cap honoured).
- Rust unit tests for `format_changes`: navigation, dialog, message, quiet, length cap, links
  added to `seen`.
- Live (`src/agent/live.rs`): a scripted conversation with fake results that include change
  summaries. Assert the model's next call after a click with a clear summary isn't `read_page`.
  Run it for every saved provider. This is behaviour, so check the rate over 5 runs rather than
  once.

## Open questions

- Is 600 characters right? Measure the summaries on Gmail, GitHub and a shop's checkout.
- Should `changes` also report a new tab or popup opened by the click? The browser already knows
  (`open_tab` with an opener). Rust could add "It opened tab 7" without the page script.
