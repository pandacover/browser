# 07. Steering and take over

Status: Proposed · Phase 2 · Size M · Depends on: 04

## Problem

Once a task starts, the user can stop it or wait. There's nothing in between:

- **No way to redirect.** A message typed while the agent works is queued in
  `AgentUi::pending` (`src/browser/agent_run.rs`, `agent_start`) and only goes out with the
  next model request, after every queued tool call of the current turn has run. If the agent is
  heading the wrong way ("no, the Work label, not Personal"), it finishes the wrong steps first.
- **The user and the agent fight over the tab.** If the user clicks or types in the tab the
  agent is working in, the agent carries on with refs and a picture of the page that are now
  wrong, and its next click can land on whatever the user just opened.
- **No hand-back for the steps only the user can do.** Password fields and the sign-in tab are
  off limits (`policy::check_page`), and the system prompt tells the agent to "say exactly what
  they need to do and stop". A captcha, a two-factor code or a sign-in therefore ends the
  task. The user does the step, then has to send a new message to get it going again.

## What others do

- **Aside** (docs): a per-task setting for follow-ups, "After the task" (queued) or "Right
  away" (the run "changes direction mid-step"); "Stop actually stops" without losing progress.
  A "screen handoff" card with a live preview for captchas, SMS codes and security keys:
  "Take control … and hand control back so the task continues from that exact page". The user
  can also just select an agent tab and use it.
- **Comet** (official blog, Nov 2025): "clear buttons to stop the Assistant or provide more
  guidance". Reviewers (2025) describe the page being blocked for manual input during a task,
  with pause and cancel. Taking over is documented only for Perplexity Computer's cloud
  desktop ("Take control / Return control"), not for Comet itself.

## Goal

- A message can redirect a running task now, not after the current turn.
- The agent notices when the user uses its tab, pauses, and picks up from the page as it is.
- The agent can hand a step to the user (captcha, sign-in, code, a choice) and wait, instead
  of ending the task.

## Non-goals

- Blocking the user's input while the agent works (Comet's approach). The user always wins.
- Solving captchas or reading codes for the user.
- Steering several tasks at once from one composer (08 decides which task the composer
  talks to).

## What the user sees

**Send now.** While a task runs, the composer placeholder stays "Add to the task while it
works". Next to Send, a small menu offers:

- **Send** (Enter): as today, goes with the next request.
- **Send now** (Ctrl+Enter / ⌘Enter): the panel shows the message, then a note row
  "Changing course…". The step in progress finishes (or is cut short if it's only reading),
  the rest of the turn's steps show as "Skipped", and the agent answers the new message.

**Pause when the user uses the tab.** The user clicks or types in the agent's tab. The tab's
glow and the element highlight (04) dim; the dock and panel show:

> Paused while you use this tab. **Continue** · **Stop**

Scrolling, moving the mouse and selecting text don't pause it. If the user does nothing for
30 seconds, the dock reads "Paused. Continue when you're done." It never resumes on its own.

**Take over.** The panel's header (and the dock) get **Take over** while a task runs. It
pauses the task the same way, without needing a click on the page first, and brings the tab on
screen. The button becomes **Hand back** (it shows for any pause; the paused card says
**Hand back** after Take over and **Continue** after a click in the tab).

**Hand back / Continue.** The agent gets a note "(The user used the tab. Look at the page
again before acting; refs from before may point at the wrong thing.)", re-reads the page, and
goes on. Sending a message (either way) while paused also ends the pause, with the same note.

**The agent asks for a hand.** For a captcha, sign-in, code or choice, a card appears in the
panel and dock, in the same place as today's approval card:

> **The agent needs you on accounts.google.com**
> Sign in with your account, then press Done.
> **Show me** · **Done** · **Stop**

The tab glows (04). Show me brings the tab on screen. Done sends the result back and the agent
goes on from the page as it is. Esc on this card is Stop, not "No".

## Design

### Tools the model sees

One new tool in `src/actions.rs` (risk `Read`: it changes nothing by itself):

```json
{
  "name": "ask_user_to",
  "description": "Hand a step to the user and wait: solving a captcha, signing in, entering a code or password, or a choice only they can make. Say exactly what to do. Returns once they press Done; read the page again after.",
  "parameters": {
    "type": "object",
    "properties": {
      "what": { "type": "string", "description": "One short instruction, e.g. \"Sign in with your account\"." },
      "tab_id": { "type": "integer", "description": "The tab it happens in. Default: the tab you're working in." }
    },
    "required": ["what"],
    "additionalProperties": false
  }
}
```

It returns "The user says they're done." followed by the tab's URL and title in a `<page>`
block (`agent::page_block`, since the title comes from the page), or, on Stop, the call ends
with the run (like any stopped call). The step reads "Waiting for you: <what>", then "Done by
you: <what>".

The system prompt line "When a step needs the user (...), say exactly what they need to do and
stop" becomes "…call ask_user_to and wait".

### Send now

`on_agent_message` gets `"sendNow"`. The steering state lives in its own module,
`src/browser/agent_run/steer.rs`, as one `Steer` field on `AgentUi` (`paused`, `now`, `reread`,
`held`), so 08 can move it into a per-task struct whole. `Browser::steer(text)`:

- Idle: starts a task, like Send.
- Otherwise `AgentUi::steer_now` adds the message row, the note row "Changing course…", and the
  message to `pending`; a pause ends (with the re-read note), and a turn held while paused is
  dropped (it was planned before this message).
- Thinking (a request is streaming): the request is cancelled and the run number bumped (its
  events are ignored), and it's asked again at once with the message (`push_pending`,
  `send_request`).
- Acting or Asking: `steer.now` is set (checked in `next_call`); the call in progress is cut if
  it can be (below); a question waiting is closed as declined ("The user changed the task.").

`next_call` checks `steer.now` before popping the next call: if set (`drop_turn`), each queued
call gets a "Skipped" row (detail "Not run") and one error result
(`chat.close_calls("Not run: the user sent a new message.")`, or "…used the tab meanwhile."
after a pause), the pending message goes into the history, and `send_request` runs.

Cutting the call in progress (`Op::can_cut`): a read (`Op::is_read()`: `Act::Read`, `Find`,
`Scroll`, `Screenshot` and `Wait`) is cut, and so is a click or typing that hasn't acted yet
(still loading or looking at its target); its row shows "Skipped" and its result says why
("Skipped: the user changed the task."). A click or typing already in its `Touch` or `Settle`
stage finishes: cutting it mid-way could leave a half-typed field, and its result is useful.

The step count (`steps`) carries on: steering is part of the same task.

### Noticing the user in the tab

Two signals, combined in Rust:

- **Windows:** the tab's controller already raises `Event::TabFocused(id)` on `GotFocus`
  (`src/win/mod.rs`). Agent input goes through the DevTools protocol and doesn't move focus,
  so focus moving into the agent's tab is the user. One catch: `focus_content()` moves focus
  into the active tab (after the panel closes, Show me, Take over); it sets
  `AgentUi::focus_by_us: Option<(TabId, Instant)>` that the handler ignores for 300 ms. This
  also catches a first click into a cross-origin frame, which the page script can't see.
- **Both systems:** the page script (`ui/agent-page.js`) listens (capture phase, on its
  document and every same-origin frame's) while the edge glow is on and not paused. Only
  trusted events count:
  - a primary-button press and release, counted on release if the selection is collapsed (so
    selecting text doesn't count), not on a scrollbar;
  - a key: in a field, a contenteditable or a select, any key but modifiers, navigation keys
    and Ctrl/⌘+C or +A; elsewhere Enter, Escape, Backspace, Delete, Tab, and printable keys
    without Ctrl/⌘ (a page's one-key shortcuts), Space unless it scrolls the page. Wheel,
    mouse moves, arrows, Page Up/Down, Home and End don't count.

  Agent input from the DevTools protocol is trusted too, so the script ignores trusted input
  inside an "agent input window": Rust calls a new `expect({ms})` entry (Windows only,
  1500 ms, capped at 5 s in the page) when a click or key starts (`start_act`, before `locate`
  or `focusEditable`), and the script ignores input until it expires. On macOS, agent clicks
  and typing are dispatched by the script itself (`isTrusted` false), so that window isn't
  needed there. When the user acts, the script posts `{"type":"userInput"}`
  (`USER_INPUT_MESSAGE`, at most every 500 ms) to the host: through `chrome.webview` on
  Windows (the existing web message handler, exact match) and `window.ipc` on macOS (the tab
  view's IPC handler, which only takes this exact body from pages other than the new tab
  page). Both post `Event::TabUserInput(id)`.

  The glow, and with it the listening, is drawn again as soon as a new page loads in the
  agent's tab (`glow_after_load`), not only at the agent's next page action.

`on_user_in_tab(id)`: if a task is busy in `id`, not already paused and not handing off in that
tab: `steer.paused = Some(Pause { since, by: PauseBy::Input, long: false })`. A paused task:

- finishes the current call if it has acted (or cuts it, as for Send now),
- doesn't start the next call (`next_call` returns early while paused),
- keeps a streaming model request running; its turn waits in `steer.held` and runs on Continue,
- shows the paused look in the page (`glow({on, paused: true})`, `highlight({mode:"paused"})`).

`Phase` stays as it is (Thinking/Acting). The pause is a separate field, so the sidebar marker
(`agent_tab_marker`) shows `{"state":"paused"}` and the toolbar button `"attn"`. After 30 s
(`agent_tick`) the pause is marked `long` and the dock reads "Paused. Continue when you're done."

On Continue (`"resume"` message) or Hand back, the re-read note "(The user used the tab. Look
at the page again before acting; refs from before may point at the wrong thing.)" goes with the
next request, and the agent continues: the queued calls of the current turn (or of the turn
held while paused) are dropped the same way as for Send now, so the model sees the note before
it acts again. A question answered while paused still runs its call: that's the user's own yes.

### The hand-off card

`ask_user_to` reuses `Ask`, with a new approval kind:

```rust
pub enum Approval {
    // …existing…
    /// The user does a step themselves: "Sign in with your account".
    Handoff { what: String, origin: String },
}
```

`ask_json` gives it `"kind": "handoff"`, the title "The agent needs you on <site>" and the body
"<what>, then press Done."; the panel and dock render Show me / Done / Stop instead of Allow /
Not now. `approve(id, true)` finishes the call with the tab's URL and title; there's no "No":
Stop is `stop_agent`. While a Handoff is up, the page-input pause is off for that tab (the user
is meant to use it), and the tab glows. `agent_escape` with a Handoff card maps to Stop, and so
does Esc in the panel or dock.

### Panel, dock, sidebar

- `ui/agent.js`: next to Send, while the agent works, a small menu (Send / Send now). Ctrl+Enter
  (⌘Enter) sends now. The header shows Take over / Hand back while busy (not during a
  hand-off). The transcript shows a paused card (Continue or Hand back, Stop). `renderDock`
  gets Take over in the busy bar and a `paused` branch: "Paused while you use this tab" with
  Continue (or Hand back) and Stop. Skipped steps get their own look (`state: "skipped"`).
- `agent_state` gains `"paused": null | {"by": "input" | "takeover", "long": bool}` and
  `ask.kind` (`"ask"` or `"handoff"`).
- `ui/chrome.js` `renderAgent`: a third state `"paused"`: "Agent paused".

### macOS

The same, without the focus signal (`TabFocused` from the click monitor isn't used for this:
it would count scrollbar presses): the page script's listeners are the only signal, and
`expect()` isn't sent because agent clicks there are synthetic. Plain-text keyboard input the
agent types through the script is synthetic too.

## Safety

- Pausing never runs anything; it only holds the queue.
- A hand-off never gives the agent anything the user typed: the result is the page's URL and
  title only, and the agent reads the page afterwards under the usual rules (password fields
  stay unreadable).
- The sign-in tab used for Sign in with ChatGPT stays off limits; `ask_user_to` with that tab
  is refused like any other call on it.
- Steering doesn't skip approvals: a call that was waiting on a question is closed as
  declined, and anything new asks again.
- Any page can post `{"type":"userInput"}` itself. All it can do is pause the agent in its own
  tab, which the user can continue.

## Testing

- Unit (`agent_run.rs`): steering while Thinking bumps the run and appends pending; steering
  while Acting closes the remaining calls with one result each (the existing
  `every_call_gets_exactly_one_result` shape); a paused task doesn't start calls; Continue
  adds the re-read note.
- Headless (`tests/agent-page.mjs`): `expect({ms})` suppresses `userInput` for the window and
  not after; untrusted events never count; scrolling and mouse moves don't count.
- Headless (`tests/ui.mjs`): the Send menu, Ctrl+Enter, the paused dock, the hand-off card's
  buttons and Esc.
- Live (`src/agent/live.rs`): a conversation where a fake `ask_user_to` result comes back and
  the model reads the page next, on each provider with credentials. (Not written yet: this
  round ran no live tests.)
- As built: the unit tests are in `steer.rs` (also: Send now while paused, a hand-off doesn't
  pause on input, our own focus moves, the hand-off card and result, which calls can be cut),
  and `actions.rs` checks the new tool. `tests/agent-page.mjs` also covers clicks, typing and
  keys that count, selecting, copying and scrollbars that don't, the agent's own script input,
  paused and ended states, same-origin frames and the `window.ipc` path.

## Open questions

- Should Send now interrupt a click that's waiting for a navigation (`Stage::Settle`)? The
  draft lets it finish; a slow page could make that feel unresponsive.
- Should the agent be able to finish a hand-off itself when it sees the page change (for
  example, the sign-in page redirects back)? Safer to keep Done explicit at first.
- Is 300 ms enough to ignore our own focus moves on slow machines?
