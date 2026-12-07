# 03. Batch actions

Status: Proposed · Phase 1 · Size M · Depends on: 01, 02

## Problem

Every page tool acts on one element. `click`, `type_text`, `select_option` and `press_key` take
one `ref`. Each call goes through the full stage machine in `src/browser/tools.rs`:

```
Load → Locate → policy check → Touch → Settle (SETTLE 700 ms, up to SETTLE_MAX 10 s)
```

Then `finish_call` returns the result, and once every call of the turn has one, a new model
request goes out (`next_call` → `send_request` in `src/browser/agent_run.rs`).

The model can put several calls in one turn, and they run one after another from `queue`. In
practice it rarely does, because it can't see results between them. So ticking 24 checkboxes
costs 24 round trips of 2–10 s each, against `MAX_STEPS` = 60 tool calls per message. Two
bulk tasks in one message hit the limit.

## What others do

- **Aside**'s agent writes Playwright-style JavaScript, so a loop over rows is one tool call
  (company blog). We're not giving the model a script engine in signed-in pages (README, "Not
  planned").
- **Comet** has a `ComputerBatch` action that bundles clicks and key presses (Zenity, Feb
  2026). It's not documented officially.
- **Anthropic** ships a client-side `browser_toolset_20260801` whose docs mention batch actions
  (the claude-api skill's tool-use notes). It's provider-specific and expects its own member
  tools, while we keep one tool set for both providers. We copy the idea, not the tool.

## Goal

- One call does up to 50 page actions in one tab: tick boxes, fill a form, open several menus.
- Approvals stay exactly as strict, but they're asked once per batch, not once per item.
- The panel shows one step with progress, not 24 rows.

## Non-goals

- Running steps across several tabs (09 does parallel work).
- Conditional logic inside a batch ("if the row says X then…"). The model reads first (02)
  and decides.

## What the user sees

One step row:

- While it runs: "Ticking 24 checkboxes · 7 of 24", with the progress ring on each item (04).
- When it's done: "Ticked 24 checkboxes".
- If some didn't run: "Ticked 22 of 24 checkboxes", with detail "2 skipped: already checked" or
  "Stopped at 9: “Archive” is covered by a dialog".

Mixed batches read "Filled 6 fields in “Checkout”" or "Did 8 actions in “Inbox”"; clicks only,
"Made 5 clicks in “Inbox”".

If a batch includes sensitive targets, the question lists them once:

```
Click these 3 on mail.google.com?
  • “Delete” in “Weekly digest · …”
  • “Delete” in “Promo: 50% off …”
  • “Delete” in “Your order shipped”
[Allow]  [Not now]
```

(The policy sees a target's name, not its role, so the title says "these 3" rather than "3
buttons". Items with different verbs read "Allow these 4 actions on …?" and keep their verbs.)

## Design

### The tool

```json
{ "name": "act",
  "description": "Several page actions in one tab, in order: click, check or uncheck, type, choose, press. For working through many items after reading them. Each step uses a ref from your last read. Stops at the first step that fails unless keep_going is true.",
  "parameters": {
    "tab_id": { "type": "integer" },
    "steps": { "type": "array", "maxItems": 50, "items": {
      "type": "object", "additionalProperties": false,
      "properties": {
        "do":    { "type": "string", "enum": ["click", "check", "uncheck", "type", "choose", "press"] },
        "ref":   { "type": "string" },
        "text":  { "type": "string", "description": "For type." },
        "value": { "type": "string", "description": "For choose: the option's text or value." },
        "key":   { "type": "string", "description": "For press." },
        "submit":{ "type": "boolean", "description": "For type: press Enter after." } },
      "required": ["do"] } },
    "keep_going": { "type": "boolean", "description": "Carry on past a failed step (default false)." } },
  "required": ["steps"] }
```

`check` and `uncheck` are new: they set a checkbox, switch, radio button or ARIA checkable to
the given state. If it's already in that state they skip it ("already checked"), so they're safe
to repeat after a partial run. That's what makes selecting rows reliable.

OpenAI's strict mode has no `maxItems` and wants every field required, so its copy lists all six
step fields as required and nullable, and `ref` is `anyOf` string, `{ref, control}` or null.
Anthropic's copy is as above, with `maxItems: 50`.

A step's `ref` may also be a row ref plus a control name from 02's header,
`{"ref":"e101","control":"Archive"}`. Then `ref` is an object, so the schema allows a string or
`{ref, control}`.

The action list in `src/actions.rs` has no array type yet. `Ty` gains `Steps`, a fixed schema
written out per provider in `anthropic_schema` and `openai_schema`, and `validate` checks each
step's fields against `do`. Steps over 50 fail validation with "At most 50 steps; split the
rest into another act."

### Running it

New `Act::Batch(Box<Batch>)` in `src/browser/tools.rs`, with the batch's code in its own module,
`src/browser/tools/batch.rs`:

```rust
pub(super) struct Batch {
    steps: Vec<Step>,        // parsed and validated
    next: usize,
    keep_going: bool,
    done: Vec<StepResult>,   // per step: Ran, Skipped(why), Failed(why), NotRun
    approved: Option<Approval>,
    origin: String,          // the tab's origin when the batch started
}
```

Stages:

1. **`LocateAll`:** one page call, `locateMany({steps, watch: true})`. It returns `locate`'s
   description for every target (role, name, sensitive, obscured, editable, checked, row text),
   or `{ok: false, error}` with 01's candidates. A step without a ref (`press`) describes the
   focused element. No scrolling happens in this pass, and `obscured` is only looked for on
   targets already on screen. It also starts 01's watch, so `changes` covers the whole batch. A
   target that's gone refuses the whole batch before anything runs ("Nothing ran: step 3
   (e131): …"), unless `keep_going` is set; then that step fails in its turn.
2. **Policy, once.** Run `policy::check_page` for each step, with the verb and target from
   `page_target`.
   - **Any `Deny`** (a password field, the sign-in tab): the whole batch is refused before
     anything runs, naming the step. A partial run isn't worth a confusing state.
   - **Asks:** they're merged. If the site isn't allowed yet, there's one `Approval::Site` ask
     (as today). Every `Sensitive` step goes into one new
     `Approval::SensitiveMany { origin, items: Vec<String> }`.
   - **Approval covers the exact items.** The items are the strings the user saw ("Click
     “Delete” in “Weekly digest”": verb, name and row text), and the approval covers exactly
     those (`policy::covers`). If a step's target reads differently at run time, that step
     fails ("It's now …, which the user didn't allow in this batch") rather than stopping the
     batch for a second question; the model can send it again on its own.
   - The site ask comes first; once the site is allowed, the batch is looked at again and
     asks for its sensitive items if it has any. `policy::check_batch` does this merging.
3. **Each step:** scroll it into view, then locate it again (positions move as rows change).
   Then act through the same code as a single call:
   - CDP mouse and key events on Windows, through `touch_run`'s branches split into a
     `fn act_step(&mut self, step, loc)`
   - page script calls on macOS.

   Then a short settle: wait until mutations have been quiet for 120 ms, at most 1.5 s, instead
   of `SETTLE` 700 ms. The page script can't wait, so Rust sleeps 120 ms and then polls a new
   `settled({token, ref})` every 100 ms; it answers whether the watch saw a mutation in the last
   120 ms and, for a box, its state now. A step after which the tab's URL changed (or the
   document is new) ends the batch. The rest are `NotRun` ("The page changed after step 9;
   steps 10–24 didn't run").

   A `check` on Windows is a DevTools click like any other; `settled` then says whether the box
   changed, and the step fails with "It didn't change: the page ignored the click." if it
   didn't. On macOS `setChecked` clicks and checks in one call. Both find the box that took the
   old one's place when a site re-renders the row on selection (01's twins, used only when
   there's exactly one). `locate` and the page actions take `{ref, control}` too.
4. **End:** 01's `changes` covers the whole batch (watch before step 1). The result:

```
Ran 24 of 24 steps on mail.google.com: checked 22 (e101, e111, … e331), 2 were already checked.
Changed: 24 rows selected. A toolbar appeared: e400 button “Archive”, e401 button “Labels”, e402 button “Move to”.
```

Ref lists longer than 10 are shortened to the first 5 and the last 2.

Esc or Stop (`stop_agent`) is checked between steps. The result then says which ran, and the
history stays valid (`close_calls`).

### Steps and limits

A batch is one tool call. Against `MAX_STEPS` it counts as `1 + steps / 10` (a 24-step batch
counts 3), so a runaway model can't do 3,000 clicks inside 60 "steps". 06 replaces the limit
with a budget that uses the same weighting.

### Undo

Page actions have no Undo today. A batch made only of `check` and `uncheck` gets one:
`Undo::Checks(tab, items)`, each item `{ref, control?, checked}` with the state before, run by
the page script's `restoreChecks`. It puts each target that still exists back
to its earlier state, with the same per-site rule (it's the user's own click on Undo, so no
ask). Other batches have no Undo, as with single clicks.

### Panel

- One `RowKind::Step` row. Its text comes from `phrases` ("Ticking 24 checkboxes"), its detail
  updates as steps run (`set_row_text` plus a progress `detail`), and the dock shows the same
  line.
- `agent.js` needs no new row kind. While it runs, the step's `detail` is the count, "7 of 24"
  (`set_row_detail`), and the sidebar's step line adds it ("ticking 24 checkboxes · 7 of 24").
  The question's items are a list under its title (`items` in the ask).
- Stop between steps gives the batch's summary as the call's result ("… The user stopped it after
  step 7; steps 8–24 didn't run."), and so does a page that stops answering mid-batch.

### macOS

Steps use the page script (`click`, `type`, `select`, a new `setChecked`). Same staging, same
results.

## Safety

- The per-site rule and the sensitive-word rule in `policy::check_page` still apply to every
  step, and so does the password rule in the page script. Only the number of questions changes.
- A batch never spans tabs or origins. If the tab's origin changes mid-batch, it stops.
- Sensitive items are listed one by one in the ask (up to 10, then "and 6 more"), so "Allow"
  never covers something the user didn't see.

## Testing

- `tests/agent-page.mjs`, with new fixtures:
  - `setChecked` on a native checkbox, an ARIA checkbox, a switch, and a label-wrapped input
  - `locateMany` with gone and obscured targets
  - a list whose rows re-render after each check.
- Rust unit tests:
  - merging policy decisions (deny wins, sensitive merge, site ask once)
  - weighting against the step limit
  - ref list shortening
  - `validate` on steps.
- Live: give the model a fake `read_list` of 30 rows and the task "select every email from
  Stripe". Assert one `act` call with `check` steps for the matching rows, on each provider.

## Open questions

- Should `check` steps on many rows be the cue for 04 to keep tick marks on screen until the
  batch ends? (04 says yes.)
- Is 50 the right cap? Gmail shows 50 rows a page, so it covers one page. Measure on bigger
  forms.
