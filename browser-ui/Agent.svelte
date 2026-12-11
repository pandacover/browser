<script>
  import { onMount } from "svelte";
  import initialize from "./agent-controller.js";

  import AgentReport from "./AgentReport.svelte";
  import AgentPrompts from "./AgentPrompts.svelte";
  import AgentMemory from "./AgentMemory.svelte";
  import AgentSetup from "./AgentSetup.svelte";
  import AgentSheet from "./AgentSheet.svelte";
  import AgentRoutines from "./AgentRoutines.svelte";
  import AgentDock from "./AgentDock.svelte";
  import AgentTranscript from "./AgentTranscript.svelte";

  let transcript;
  let report;
  let prompts;
  let routineSheet;
  let routines;
  let setup;
  let memory;
  let dock;
  let mac = $state(false);
  let icons = $state({});
  let handlers;
  onMount(() => {
    initialize({ transcript, dock, report, prompts, routineSheet, routines, setup, memory }, (value) => {
      handlers = value;
      icons = value.icons;
      mac = value.mac;
    });
  });
</script>

<!-- One page, two places: the panel beside the page in the last card, and the dock, a small
     card over the page while the agent works with the panel closed. The host says which in
     every state message ({type:"state", mode:"panel"|"dock", ...}); see agent.js. -->
<svg width="0" height="0" style="position:absolute" aria-hidden="true">
  <defs>
    <linearGradient id="agent-grad" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#c9a6f5"/><stop offset=".45" stop-color="#9ca9f2"/><stop offset="1" stop-color="#74c4f3"/>
    </linearGradient>
  </defs>
</svg>

<section id="panel" hidden>
  <header class="agent-head">
    <button id="chats" class="chat-title" title="Tasks and chats" aria-haspopup="menu"><span id="title">Agent</span></button>
    <span class="grow"></span>
    <button id="takeover" class="tb-text" title="Take over" hidden></button>
    <button id="new-chat" class="tb" title="New task" aria-label="New task"></button>
    <button id="close" class="tb" aria-label="Close the agent"></button>
  </header>
  <div id="chat-error" class="run-status" role="status" hidden></div>
  <div id="run-status" class="run-status" role="status" hidden></div>
  <div id="outside-asks" class="outside-asks"></div>
  <AgentSetup bind:this={setup} {icons} {mac} choose={(provider) => handlers.chooseSetup(provider)} />
  <AgentMemory bind:this={memory} {icons} send={(cmd, args) => handlers.send(cmd, args)} />
  <div id="notes" class="setup notes" hidden></div>
  <div id="sites" class="sites" hidden></div>
  <div id="tools" class="sites tools" hidden></div>
  <div id="vault" class="sites vault" hidden></div>
  <div id="outside" class="sites outside" hidden></div>
  <div id="folders" class="setup folders" hidden></div>
  <AgentRoutines bind:this={routines} {icons} send={(cmd, args) => handlers.send(cmd, args)} />
  <AgentTranscript bind:this={transcript} {icons} {mac} toggle={(kind, id, open) => handlers.toggle(kind, id, open)} />
  <div id="outputs" class="outputs" aria-label="Files from this chat" hidden></div>
  <div id="worker-bar" class="worker-bar" hidden><span class="wb-text"></span><button type="button" class="btn-quiet solo">Back to the task</button></div>
  <form id="composer" class="composer" autocomplete="off" hidden>
    <div id="ctx-row" class="ctx-row">
      <button id="target-picker" class="ctx target-picker" type="button" aria-haspopup="menu" aria-controls="menu" aria-expanded="false" hidden>
        <span class="target-label">Tab</span><span id="target-title"></span>
        <svg class="target-chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="M5.25 6.75L8 9.5l2.75-2.75"/></svg>
      </button>
      <span class="ctx" id="ctx" hidden></span><span id="attached" class="attached"></span><button type="button" id="history-chip" class="ctx toggle" aria-pressed="false" title="Send the titles and addresses of recent pages that match your message"></button>
    </div>
    <div id="suggest" class="suggest" hidden></div>
    <div id="history-note" class="history-note" hidden>Sends the titles and addresses of pages you visited in the last 7 days that match your message.</div>
    <div class="field">
      <div id="ghost" class="ghost" aria-hidden="true" hidden></div>
      <textarea id="input" rows="2" spellcheck="true" aria-label="Message the agent"></textarea>
    </div>
    <div id="voice-bar" class="voice-bar" role="status" hidden></div>
    <div class="row">
      <button id="model" type="button" class="model" aria-haspopup="menu" title="Model"></button>
      <span class="grow"></span>
      <button id="stop" type="button" class="stop" hidden><span class="sq"></span>Stop<kbd>Esc</kbd></button>
      <button id="mic" type="button" class="mic" aria-label="Talk" aria-pressed="false"></button>
      <button id="send" type="submit" class="send" aria-label="Send" disabled></button>
      <button id="send-more" type="button" class="send-more" aria-label="More ways to send" aria-haspopup="menu" hidden></button>
    </div>
  </form>
  <AgentPrompts closeIcon={icons.x} bind:this={prompts} dismiss={() => handlers.closeSheet()} />
  <!-- A routine (19): New routine, Edit, Repeat… on a sent message, Change on a proposal. -->
  <AgentSheet id="rsheet" title="Routine editor" bind:this={routineSheet} dismiss={() => handlers.closeRoutineForm()}>
    <form id="rform" class="pform rform" autocomplete="off">
      <h3 id="rform-title">New routine</h3>
      <label>Name<input name="name" maxlength="60" spellcheck="false" placeholder="Named after what it does"></label>
      <label>What to do<span class="rprompt"><textarea name="prompt" rows="4" placeholder="Type / for a saved prompt"></textarea></span></label>
      <label>When<select name="kind">
        <option value="once">Once</option>
        <option value="every">Every few minutes</option>
        <option value="daily">Daily</option>
        <option value="weekdays">Weekdays</option>
        <option value="weekly">Weekly</option>
        <option value="trigger">When a page changes</option>
      </select></label>
      <div class="rfields">
        <label data-k="date">Date<input type="date" name="date"></label>
        <label data-k="at">At<input type="time" name="at" value="09:00"></label>
        <label data-k="minutes">Every<span class="runit"><input type="number" name="minutes" min="15" step="5" value="60">minutes</span></label>
        <fieldset data-k="days" class="rdays"><legend>On</legend>
          <label><input type="checkbox" name="day" value="1">Mon</label><label><input type="checkbox" name="day" value="2">Tue</label><label><input type="checkbox" name="day" value="3">Wed</label><label><input type="checkbox" name="day" value="4">Thu</label><label><input type="checkbox" name="day" value="5">Fri</label><label><input type="checkbox" name="day" value="6">Sat</label><label><input type="checkbox" name="day" value="7">Sun</label>
        </fieldset>
        <label data-k="url">Page<input type="url" name="url" placeholder="https://…" spellcheck="false"></label>
        <label data-k="watch">Words to watch, if only part of the page matters<input name="watch" maxlength="200" placeholder="Price" spellcheck="false"></label>
        <label data-k="check">Check every<span class="runit"><input type="number" name="check" min="15" step="5" value="30">minutes</span></label>
      </div>
      <AgentReport bind:this={report} />
      <label>Model<select name="model"></select></label>
      <p class="fine">It runs only while this browser is open, with the sites you've allowed. Anything new waits for you.</p>
      <div class="perr" role="alert"></div>
      <div class="actions"><button type="button" class="btn-quiet solo" data-ract="cancelForm">Cancel</button><button type="submit" class="btn-primary solo">Save</button></div>
    </form>
  </AgentSheet>
  <div id="menu" class="menu" hidden></div>
</section>

<AgentDock bind:this={dock} {icons} {mac} />
