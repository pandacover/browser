# 02. Reading pages at scale

Status: Proposed · Phase 1 · Size M · Depends on: none

## Problem

The agent can't see a whole inbox, search results page or table.

- `read_page` calls the page script's `snapshot` with `READ_CHARS` 12,000 and `READ_ELEMENTS`
  250 (`src/browser/tools.rs`). The text is cut at 12,000 characters with "[The text was cut off
  here. Use find …, or scroll and read again.]". Elements past 250 are dropped, on-screen ones
  first.
- There's no way to get the next part. Scrolling and reading again repeats everything already
  seen and costs another full read.
- A Gmail inbox row has about ten interactive parts (checkbox, star, importance marker, sender,
  subject link, snooze, archive, delete, mark read, more). So 250 elements cover about 25 of the
  50 rows on a page, and the element list doesn't say which controls belong to which row.
- `find` returns at most `limit` matches (default 20, page script max 100) of text context and
  elements whose accessible name contains the text. It can't ask for "every checkbox in the
  list".

So "which of these 50 emails are from Stripe" needs several reads, guesses and scrolls. For
the model, each row is just loose text plus a pile of unlabelled refs.

## What others do

- **Aside** reads "a modified accessibility tree with ref IDs, adding focus state, iframe ID and
  clickable state", and claims its snapshot is 70% smaller than a competing tool's. Because its
  agent writes Playwright-style code, it can loop over rows in code. Company blog only.
- **Comet** uses a `ReadPage` action over the accessibility tree (Zenity). Reviewers report
  incomplete lists: it "stopped at 9 of 30+ items" (DataCamp) and stalled in infinite scroll
  (MakeUseOf).

Neither documents a row-level reading tool. That's a chance to do better.

## Goal

- Read a long page in parts, without repeating what was already read.
- Read a list or table as rows, each with refs for its own controls.
- Find every element of a kind (all checkboxes in the list) in one call.
- Keep the cost per read about where it is today, or lower.

## Non-goals

- Acting on many rows at once (03).
- Reading cross-origin frames. Same-origin frames are read today, and that stays.

## What the user sees

Steps read "Reading the list in “Inbox”" (`read_list`) or "Reading more of “Inbox”"
(`read_page` with `from`). Fewer scroll steps.

## Design

### `read_page` gains `from` and `within`

```json
{ "name": "read_page",
  "parameters": {
    "tab_id":  { "type": "integer" },
    "from":    { "type": "string", "description": "The cursor a cut-off read gave, to read the next part." },
    "within":  { "type": "string", "description": "A ref: read only inside this element (a list, a form, a dialog)." } } }
```

Page script: `snapshot` keeps the last full `collect()` result in `state.snap = { id, text,
els, mutations }`. The full pass has no character cap, up to 400,000 characters and 5,000
elements. Each call returns one slice: 12,000 characters of text and 250 elements. When there's
more, the result carries `next: "s3:24000:500"` (snap id, text offset, element index). A slice's
elements are the ones whose place in the text falls inside its text, so a part's controls go
with its words; when 250 come before the 12,000 characters run out, the text stops where the
first element left out starts. (The old "on-screen elements first" order is gone: it can't page
without overlap.) Rust checks a cursor's shape before sending it.
Each slice keeps the snapshot's other fields, including the `flags` that 11's screening adds
for the part of the page in that slice.

A call with `from` slices the stored pass instead of walking the page again, so the parts fit
together. If the document has changed a lot since (a mutation count kept by a cheap
`MutationObserver` that counts but stores nothing), the page script re-collects. It then
resumes at the same text offset, and the result says "The page changed since the last part;
some of this may repeat."

`within` runs `collect` from the given element instead of `body`. That's the cheap way to read
just a dialog, a form or one list.

`format_snapshot` prints the cursor: "[More below. Next part: read_page from “s3:24000:500”.]"

### `read_list`: rows with their controls

A new read-only tool:

```json
{ "name": "read_list",
  "description": "The rows of a list or table on the page (emails, results, files, products), each with the refs of its own controls. Best for working through many items.",
  "parameters": {
    "tab_id": { "type": "integer" },
    "within": { "type": "string", "description": "A ref inside or around the list. Leave out to use the page's main list." },
    "from":   { "type": "integer", "description": "First row to return (0-based)." },
    "limit":  { "type": "integer", "description": "Rows to return, at most 100 (default 50)." },
    "more":   { "type": "boolean", "description": "Scroll the list to load more rows first (for lists that load as you scroll)." } } }
```

Finding the list (page script, new `rows(a)`):

1. Start from `within`, or from the largest scrollable or `main` region.
2. Score candidate containers by how many direct children (or grandchildren, for `tbody`) have
   the same tag, role and a similar class signature, and each contain visible text plus at
   least one interactive element.
3. Roles score higher: `grid`, `table`, `listbox`, `list`, `feed`, `tr`, `[role=row]`, `li`,
   `article`, `[role=option]`. The highest-scoring container wins.
4. Gmail's message list is a `table` with `role=grid` rows, so it's found without Gmail-specific
   code. 05 can still name the container for robustness.

Each row returns:

- `ref`: the row itself
- `text`: cell texts (or block texts) joined with " · ", cut to 200 characters, leaving out the
  names of buttons, checkboxes and fields (they're in `controls`); link text stays
- `controls`: at most 6 of its interactive elements, as `{ref, role, name, checked?}`
  - a checkbox first, then the main link, then buttons
  - names that are the same in every row ("Archive", "Delete") are shortened to the role and
    name once in a header line, instead of being repeated per row.

The list header gives the container's accessible name or nearest heading, how many rows are
rendered, any total the page shows ("1–50 of 2,345"), and whether the list scrolls or
virtualises.

Rust prints it compactly, about 120 characters a row (50 rows ≈ 6,000 characters ≈ 1,500
tokens, less than one `read_page`):

```
Tab 4: list “Inbox” in <page url=… title=…>
Rows 1–50 of “1–50 of 2,345”. Each row has: checkbox, link to open it, buttons Archive, Delete, Mark as read, Snooze.
1  e101 ☐ e102 | Stripe · Your receipt from Acme · Dec 6
2  e111 ☐ e112 | GitHub · [repo] New issue: … · Dec 6
…
[More rows: read_list from 50, or with more=true to load the next ones.]
```

The repeated per-row buttons keep their refs: each row's `shared` lists them in the header's
order (`null` where a row lacks one), though Rust doesn't print them. Instead of a stored
`rowControls` table, the page script resolves `{"ref":"e101","control":"Archive"}` on demand: the
row's first control with that name. 03's `act` steps accept either form. Rust prints the
header's names as "Every row also has: button “Archive”, …", and the rows as
`1  e101 ☐ e102 | Stripe · Your receipt from Acme · Dec 6 | e103 link`, with a link's name left
out when the row's text already has it. The list's name is inside the `<page>` fencing.

`more: true` scrolls the list's scroller (`pickScroller`) by a viewport, waits for mutations to
go quiet (≤ 1.5 s), and repeats until `limit` new rows or no growth. Rows already returned are
told apart by node identity (refs), not by text. The page script can't wait (every call is
synchronous), so Rust runs the loop: `rows({phase: "scroll"})` scrolls a screen and starts
counting mutations, Rust waits 250 ms, then `rows({phase: "take"})` returns the rows not
returned before, or `{settling: true}` while the list changed in the last 200 ms (at most 1.5 s
after the scroll), and Rust polls again. At most 10 rounds; a round with no new rows ends it.

Links in rows go into `grants.seen`, as `element_line` does, so opening a row's link doesn't
ask.

### `find` gets `role` and a higher `limit`

```json
{ "name": "find",
  "parameters": {
    "text":   { "type": "string" },
    "role":   { "type": "string", "description": "Only elements with this role: checkbox, button, link, textbox, row, option…" },
    "within": { "type": "string" },
    "limit":  { "type": "integer", "description": "At most this many (default 20, max 200)." },
    "tab_id": { "type": "integer" } } }
```

`text` stays required, but may be empty when `role` is given. Rust prints one line per element,
as now, plus "and N more". Roles that aren't controls (`row`, `listitem`, `list`, `navigation`,
`form`, `heading`…) match ARIA roles and the tags that imply them (`tr`, `li`, `ul`, `nav`…),
which is also how to get a `within` ref for a region.

### Cost

Today a read is up to 12,000 characters of text plus about 250 × 70 characters of element
lines, 25–30 k characters in all (≈ 7–8 k tokens), and the same again on every later request.
`read_list` replaces most reads in list-heavy tasks at a quarter of that. 06 drops old reads
from what's sent.

### Files

- `src/actions.rs`: the `read_list` action (Risk `Read`); new params for `read_page` and `find`.
  Mind the OpenAI strict schema in `openai_schema` (every param required and nullable).
- `src/browser/tools.rs`: `Act::ReadList(Value)`, `format_list`, cursor passing; phrases
  "Reading the list in …".
- `ui/agent-page.js`: `state.snap`, `snapshot` slicing, `rows`, a `within` option for
  `collect`/`find`, a `role` filter.
- macOS: page script only; no difference.

## Safety

All output is page data inside `agent::page_block`. Row text from email subjects is attacker
controlled; nothing changes there (11 adds screening). No new write capability.

## Testing

- `tests/agent-page.mjs`, with new fixtures:
  - a Gmail-like grid (50 rows × 10 controls)
  - a `ul` of results
  - a virtualised list that renders 20 rows at a time
  - a table with a header row
  - a page with 300 k characters (paging covers all of it, slices don't overlap, and re-collect
    after a big change).
- Rust unit tests for `format_list` (header de-duplication, length) and cursor parsing.
- Live: a fake `read_list` result for an inbox, with the task "select every email from Stripe".
  Assert the model's next call uses the row controls (03) instead of `read_page`.

## Open questions

- Should `read_page` drop element lines for controls that `read_list` would cover? That makes
  it smaller, but it's two ways of seeing one page.
- Is header de-duplication by name enough on sites that put the sender's name in the
  checkbox's label?
