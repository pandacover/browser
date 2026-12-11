<script>
  import { Switch } from "bits-ui";

  let { send, icons } = $props();
  let model = $state.raw({ list: [] });

  export function render(snapshot) { model = snapshot; }

  function last(routine) {
    if (routine.attention) return `Needs attention: ${routine.attention.question}`;
    if (routine.running) return "Running now";
    if (!routine.lastLabel) return "Not run yet";
    return routine.last ? `${routine.lastLabel} · ${routine.last}` : routine.lastLabel;
  }

  function next(routine) {
    if (routine.paused || model.pausedAll) return "Paused";
    return routine.next ? `${routine.trigger ? "Next check" : "Next"}: ${routine.next}` : "";
  }
</script>

<div id="routines" class="setup routines" hidden>
  <h1>Routines</h1>
  <p class="lead">Tasks the agent does on a schedule or when a page changes, while this browser is open. Anything it isn't already allowed to do waits for you.</p>
  <div class="rtop">
    <button type="button" class="btn-primary solo" data-ract="new">{@html icons.plus || ""}New routine…</button>
    <span class="switch">
      <Switch.Root class="agent-switch" data-rall aria-labelledby="pause-routines-label"
        bind:checked={() => !!model.pausedAll, (on) => send("routinePauseAll", { on })}><Switch.Thumb /></Switch.Root>
      <span id="pause-routines-label">Pause all routines</span>
    </span>
  </div>
  <div class="rlist">
    {#each model.list || [] as routine (routine.id)}
      <div class="rrow" class:attn={!!routine.attention} class:paused={routine.paused} data-rid={routine.id}>
        <button type="button" class="rname" data-ract="open">{@html routine.attention ? icons.hand : icons.clock}<span>{routine.name}</span></button>
        <span class="rwhen">{routine.when}</span><span class="rlast">{last(routine)}</span><span class="rnext">{next(routine)}</span>
        <div class="pacts">
          <button type="button" data-ract="pause">{routine.paused ? "Resume" : "Pause"}</button>
          <button type="button" data-ract="run" disabled={routine.running}>Run now</button>
          <button type="button" data-ract="edit">Edit</button><button type="button" data-ract="delete">Delete</button>
        </div>
      </div>
    {:else}
      <p class="rempty">No routines yet. Hover a message you sent and choose Repeat…, or make one here.</p>
    {/each}
  </div>
  <span class="switch rlogin">
    <Switch.Root class="agent-switch" data-rlogin aria-labelledby="start-at-login-label"
      bind:checked={() => !!model.atLogin, (on) => send("routineAtLogin", { on })}><Switch.Thumb /></Switch.Root>
    <span id="start-at-login-label">Start at login, hidden, so routines can run</span>
  </span>
  <div class="rerr" role="alert">{model.error || ""}</div>
  <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeRoutines">Back to the chat</button></div>
</div>
