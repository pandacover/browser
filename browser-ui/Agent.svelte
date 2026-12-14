<script>
  import ControlHint from "./ControlHint.svelte";
  import { flushSync, onMount } from "svelte";
  import initialize from "./agent-controller.js";

  import AgentReport from "./AgentReport.svelte";
  import AgentPrompts from "./AgentPrompts.svelte";
  import AgentMemory from "./AgentMemory.svelte";
  import AgentSetup from "./AgentSetup.svelte";
  import AgentSheet from "./AgentSheet.svelte";
  import AgentRoutines from "./AgentRoutines.svelte";
  import AgentDock from "./AgentDock.svelte";
  import AgentTranscript from "./AgentTranscript.svelte";
  import AgentSites from "./AgentSites.svelte";
  import AgentNotes from "./AgentNotes.svelte";
  import AgentOutside from "./AgentOutside.svelte";
  import AgentTools from "./AgentTools.svelte";
  import AgentVault from "./AgentVault.svelte";
  import AgentFiles from "./AgentFiles.svelte";
  import AgentPanel from "./AgentPanel.svelte";

  let models = $state.raw([]);
  let defaultModel = $state("");
  function setModels(list, label) {
    flushSync(() => { models = list; defaultModel = label; });
  }

  let panel;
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
  let handlers = $state.raw();
  onMount(() => {
    initialize({ panel, setModels, transcript, dock, report, prompts, routineSheet, routines, setup, memory }, (value) => {
      handlers = value;
      icons = value.icons;
      mac = value.mac;
    });
  });
</script>

<!-- One page, two places: the full-height sidebar, and the dock, a small
     card over the page while the agent works with the panel closed. The host says which in
     every state message ({type:"state", mode:"panel"|"dock", ...}); see agent-controller.js. -->
<svg width="0" height="0" style="position:absolute" aria-hidden="true">
  <defs>
    <linearGradient id="agent-grad" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#c9a6f5"/><stop offset=".45" stop-color="#9ca9f2"/><stop offset="1" stop-color="#74c4f3"/>
    </linearGradient>
  </defs>
</svg>

<AgentPanel bind:this={panel} {handlers} {mac} {icons}>
  {#snippet children(state, screen)}
    <AgentOutside outside={state?.outside} open={screen.outside} />
    <AgentSetup bind:this={setup} {icons} {mac} choose={(provider) => handlers.chooseSetup(provider)} />
    <AgentMemory bind:this={memory} {icons} send={(cmd, args) => handlers.send(cmd, args)} />
    <div id="notes" class="setup notes" hidden={!screen.notes}>
      {#if screen.notes}<AgentNotes notes={state.notes} edit={screen.noteEdit} error={screen.noteError} />{/if}
    </div>
    <div id="sites" class="sites" hidden={!screen.sites}>
      {#if screen.sites}<AgentSites {state} />{/if}
    </div>
    <div id="tools" class="sites tools" hidden={!screen.tools}>
      {#if screen.tools}<AgentTools mcp={state.mcp} {screen} />{/if}
    </div>
    <div id="vault" class="sites vault" hidden={!screen.vault}>
      {#if screen.vault}<AgentVault vault={state.vault} />{/if}
    </div>
    <AgentRoutines bind:this={routines} {icons} send={(cmd, args) => handlers.send(cmd, args)} />
    <AgentTranscript bind:this={transcript} {icons} {mac} toggle={(kind, id, open) => handlers.toggle(kind, id, open)} />
    <AgentFiles folders={state?.folders} files={state?.files} open={screen.folders} showOutputs={!screen.title} />
  {/snippet}
  {#snippet overlays()}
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
        <label>Model<select name="model">
          <option value="">Default{defaultModel ? " (" + defaultModel + ")" : ""}</option>
          {#each models as model}<option value={model.id}>{model.label}</option>{/each}
        </select></label>
        <p class="fine">It runs only while this browser is open, with the sites you've allowed. Anything new waits for you.</p>
        <div class="perr" role="alert"></div>
        <div class="actions"><button type="button" class="btn-quiet solo" data-ract="cancelForm">Cancel</button><button type="submit" class="btn-primary solo">Save</button></div>
      </form>
    </AgentSheet>
    <div id="menu" class="menu" hidden></div>
  {/snippet}
</AgentPanel>

<AgentDock bind:this={dock} {icons} {mac} />

<ControlHint />
