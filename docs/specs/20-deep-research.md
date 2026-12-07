# 20. Deep research

Status: Proposed · Phase 4 · Size M · Depends on: 09, 14

## Problem

Research questions ("compare the five best-reviewed mid-range e-bikes under 2,000 with range,
weight and warranty") make the agent open one page at a time in the user's tab, read it into
the conversation, and move on. With `read_page` capped at 12,000 characters per read and the
whole history sent on every request, it reads a handful of pages before the answer gets long
and expensive, and it often stops at search result snippets. The answer is chat text with
links, which is hard to reuse; it doesn't say which claims it couldn't check.

## What others do

- **Aside Ultrabrowse** (its own docs): highest reasoning level plus a "proactive multi-source
  browsing loop"; "spawns parallel research subagents to inspect primary pages rather than
  relying on search snippets"; widens to signed-in sites, open tabs, history, memory and
  allowed folders; "flags paywalls or missing sign-ins instead of guessing"; returns cited
  tables or files in an Outputs panel; costs more and takes longer (no numbers given).
- **Comet**: deep research lives in Perplexity itself (search with sources), not as a browser
  agent mode; Perplexity Computer coordinates up to 16 agents (official changelog, Nov 2026).

## Goal

- A research mode the user picks per message: it plans, reads primary pages in parallel,
  cross-checks, and returns a cited table or document.
- It says what it couldn't reach (paywall, sign-in needed, blocked) instead of guessing.
- The user sees the expected time and cost before it starts, and its progress while it runs.

## Non-goals

- A separate search engine or index; it uses the web through the browser like the agent does.
- Writing to sites. Research mode reads only.
- Bypassing paywalls.

## What the user sees

1. In the model menu, under effort, a new choice: **Research** ("Reads many sources in
   parallel and returns a cited table. Slower; uses more of your plan or key."). It applies to
   the next message only and shows as a chip in the context row: **Research ×**.
2. On send, the agent first shows a plan card, without acting:

   > **Research plan**
   > Questions: range, weight, warranty, price, review scores
   > Sources: manufacturer pages, 3 review sites, 2 retailers · about 15 pages
   > Output: a table with a source for every cell
   > Usually 3–6 minutes · roughly 10–20× a normal message
   > **Start** · **Change** · **Cancel**

   The time and cost line comes from the plan's page count and the model's price table.
3. While it runs: one step row per sub-agent ("Reading 4 review pages", with a count), and the
   agent tab group (08) fills with muted tabs. The user keeps browsing.
4. The result: a short summary in the chat and an output card (14): **E-bike comparison —
   table, 6 rows, 21 sources** with **Open**, **Copy**, **Save as CSV**. Each cell links to its
   source; cells it couldn't fill say why ("Paywalled: wsj.com", "Needs sign-in: …",
   "Conflicting: 2 sources disagree").
5. Paywalled or sign-in pages are listed under the summary: "Couldn't read: … Sign in and
   press **Retry these**."

## Design

### Mode

A per-message flag `research: true` on `send` from the panel. It changes three things for that
task only:

- The task prompt gets a research brief (as a user-message block, not the system prompt, so
  caching holds): plan first, prefer primary sources, cite every claim, mark what's unknown.
- Effort is set to the highest the model allows for the planning and final turns (Anthropic
  `output_config.effort: "high"`; OpenAI `reasoning.effort` where accepted).
- The step limit rises (06) and the read-only rule applies: tools of `Risk::Page` other than
  `scroll`, and tools of `Risk::Consequential`, are refused with "Research mode only reads."

### Flow

1. **Plan turn.** The model gets one tool, `research_plan {questions: [string], sources:
   [{kind: "search"|"url"|"site", value}], output: {kind: "table"|"document", columns?}}`.
   The browser shows the plan card and waits for **Start**. **Change** puts the plan's text in
   the composer to edit.
2. **Fan-out.** On Start, the main agent calls `run_in_parallel` (09) with one item per source
   group (the questions go in the item's `notes`), `may_act: false` and `result_fields:
   ["claims", "unreachable"]`. Workers get 09's read-only tool set (`navigate`, `read_page`,
   `find`, `scroll`, `read_list` from 02, `search_history`, `search_bookmarks`). Research
   raises 09's default of 3 workers at once to 6, each in its own agent tab.
3. **Sub-agent result.** Each returns claims, not prose:

   ```json
   {"claims": [{"question": "range", "subject": "Model X", "value": "80 km", "quote": "Up to 80 km",
                "url": "https://…", "seen": "2026-12-07"}],
    "unreachable": [{"url": "https://…", "why": "paywall"}]}
   ```

   `quote` is at most 200 characters of page text, kept so the user can check the cell.
4. **Cross-check turn.** The main agent gets all claims, flags conflicts, may run one more
   round of sub-agents for gaps (at most 2 rounds), then calls `research_output` with the
   table or document.
5. **Output.** `research_output` becomes an output (14): a table (`columns`, `rows`, each cell
   `{value, sources: [n], note?}`) or a Markdown document with numbered citations.

### Unreachable pages

The page script already reports what it sees; `read_page` adds a `blocked` hint when the main
text is short and the page has a known paywall or sign-in pattern (a password field, common
paywall selectors, HTTP 401/403/402 from the navigation result). Sub-agents report these as
`unreachable` rather than guessing; **Retry these** after signing in re-runs just those jobs.

### Cost and time estimate

`estimate(plan) = pages × (avg read tokens) + rounds × (cross-check tokens)`, priced from a
small table per model in `src/agent/` (input and output price per million tokens), shown as a
multiple of the user's average message cost and, for keys, an approximate amount. For the
ChatGPT plan, only the multiple (plan usage has no price).

### macOS

Same, except sub-agents can't take screenshots (no DevTools protocol in WebKit here), which
research doesn't need.

## Safety

- Read only: the policy refuses clicking, typing and consequential actions in research tasks,
  so a page's injected instructions can't make it act.
- Sub-agents navigate only to plan sources, links found on pages they read, and search results
  (the existing `check_navigate` rules; made-up addresses still ask).
- Results quote at most 200 characters per claim, so research outputs don't copy whole pages.
- The plan card shows what will be sent where before anything is read.

## Testing

- Unit: the read-only rule refuses `click`/`type_text`/`delete_space` in a research task; the
  estimate is monotonic in pages; a table output validates (every cell has a source or a note).
- Headless: the plan card's Start/Change/Cancel; the output card renders a table with linked
  cells and "Couldn't read" notes.
- Live: `live_research_small` runs a 3-source plan against fixture pages served locally and
  checks every cell cites one of them.

## Open questions

- Should research use the user's signed-in sites by default (as Ultrabrowse does), or only
  when the plan names them? Default: only when named, since it widens what is sent to the
  provider.
- Is a document output worth it in the first version, or only tables?
