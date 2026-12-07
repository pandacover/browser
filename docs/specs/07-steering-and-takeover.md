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
pauses the task the same way, without needing a click on the page first. The button becomes
**Hand back**.

**Hand back / Continue.** The agent gets a note "(The user used the tab. Look at the page
again before acting.)", re-reads the page, and goes on.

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

It returns `"The user says they're done. The page is now: <url> “<title>”."` or, on Stop,
the call ends with the run (like any stopped call).

The system prompt line "When a step needs the user (...), say exactly what they need to do and
stop" becomes "…call ask_user_to and wait".

### Send now

`on_agent_message` gets `"sendNow"`. In `agent_run.rs`:

```rust
fn steer(&mut self, text: &str) {
    if !self.agent.busy() { return self.agent_start(text, None); }
    self.agent.add_row(RowKind::User, text, "");
    self.agent.pending.push(text.to_string());
    match self.agent.phase {
        // A request is streaming: drop it and ask again with the message.
        Phase::Thinking => {
            self.agent.cancel.store(true, Ordering::Relaxed);
            self.agent.run += 1;            // the old turn's events are ignored
            self.agent.add_row(RowKind::Note, "Changing course…", "");
            self.push_pending();
            self.send_request();
        }
        // Calls are running or waiting on the user.
        Phase::Acting | Phase::Asking => {
            self.agent.steer = true;        // checked in next_call
            if let Some(op) = &self.agent.op { if op.is_read() { self.cut_op("Skipped: the user changed the task."); } }
            if let Some(ask) = self.agent.ask.take() { self.finish_call(&ask.call.id, ask.row, Outcome::Declined("The user changed the task.".into())); }
            self.agent_continue();
        }
        Phase::Idle => unreachable!(),
    }
}
```

`next_call` checks `steer` before popping the next call: if set, it clears the queue with
`chat.close_calls("Not run: the user sent a new message.")`, marks those rows Skipped,
appends the pending message (`push_pending`) and calls `send_request`. A click or typing step
already in its `Touch` or `Settle` stage is allowed to finish: cutting it mid-way could leave
a half-typed field, and its result is useful.

`Op::is_read()` is true for `Act::Read`, `Find`, `Scroll`, `Screenshot` and `Wait`.

The step count (`steps`) carries on: steering is part of the same task.

### Noticing the user in the tab

Two signals, combined in Rust:

- **Windows:** the tab's controller already raises `Event::TabFocused(id)` on `GotFocus`
  (`src/win/mod.rs`). Agent input goes through the DevTools protocol and doesn't move focus,
  so focus moving into the agent's tab is the user. One catch: `focus_content()` moves focus
  into the active tab after the panel closes; it sets a `focus_by_us: Option<(TabId, Instant)>`
  that the handler ignores for 300 ms.
- **Both systems:** the page script (`ui/agent-page.js`) adds capture-phase listeners for
  `pointerdown` and `keydown` with `isTrusted`. Agent input from the DevTools protocol is
  trusted too, so the script ignores events inside an "agent input window": Rust calls a new
  `expect({ms})` entry before each `Touch` and the script ignores events until it expires.
  On macOS, agent clicks are dispatched by the script itself (`isTrusted` false), so that
  window isn't needed there. When the user acts, the script posts `{"type":"userInput"}` to
  the host. Windows sends it through the existing web message path for tab views; macOS
  through the tab view's IPC handler (only from the top frame, like the new-tab messages).

In `agent_run.rs`, `on_user_in_tab(id)`: if a task is busy in `id` and not already paused:
`self.agent.paused = Some(Pause { since: Instant::now(), by: PauseBy::Input })`. A paused
task:

- finishes the current call if it's past `Locate` (or cuts it if it's only reading),
- doesn't start the next call (`next_call` returns early while paused),
- keeps a streaming model request running; its turn waits in `paused_turn` and runs on Continue.

`Phase` stays as it is (Thinking/Acting). `paused` is a separate flag, so the sidebar marker
(`agent_tab_marker`) shows `{"state":"paused"}` and the toolbar button `"attn"`.

On Continue (`"resume"` message) or Hand back, `pending` gets "(The user used the tab. Look at
the page again before acting; refs from before may point at the wrong thing.)" and the agent
continues: the queued calls of the current turn are dropped the same way as for Send now, so
the model sees the note before it acts again.

### The hand-off card

`ask_user_to` reuses `Ask`, with a new approval kind:

```rust
pub enum Approval {
    // …existing…
    /// The user does a step themselves: "Sign in with your account".
    Handoff { what: String, origin: String },
}
```

`ask_json` renders it with the buttons Show me / Done / Stop instead of Allow / Not now.
`approve(id, true)` finishes the call with the tab's URL and title; there's no "No": Stop is
`stop_agent`. While a Handoff is up, the page-input pause is off (the user is meant to use the
tab). `agent_escape` with a Handoff card maps to Stop.

### Panel, dock, sidebar

- `ui/agent.js`: the Send button gets a split menu (Send / Send now). Ctrl+Enter sends now. The
  header shows Take over / Hand back while busy. `renderDock` gets a `paused` branch:
  "Paused while you use this tab" with Continue and Stop.
- `agent_state` gains `"paused": bool` and the hand-off card.
- `ui/chrome.js` `renderAgent`: a third state `"paused"`: "Agent paused".

### macOS

The same, without the focus signal: the page script's listeners are the only signal, and
`expect()` isn't needed because agent clicks there are synthetic. Plain-text keyboard input
the agent types through the script is synthetic too.

## Safety

- Pausing never runs anything; it only holds the queue.
- A hand-off never gives the agent anything the user typed: the result is the page's URL and
  title only, and the agent reads the page afterwards under the usual rules (password fields
  stay unreadable).
- The sign-in tab used for Sign in with ChatGPT stays off limits; `ask_user_to` with that tab
  is refused like any other call on it.
- Steering doesn't skip approvals: a call that was waiting on a question is closed as
  declined, and anything new asks again.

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
  the model reads the page next, on each provider with credentials.

## Open questions

- Should Send now interrupt a click that's waiting for a navigation (`Stage::Settle`)? The
  draft lets it finish; a slow page could make that feel unresponsive.
- Should the agent be able to finish a hand-off itself when it sees the page change (for
  example, the sign-in page redirects back)? Safer to keep Done explicit at first.
- Is 300 ms enough to ignore our own focus moves on slow machines?
