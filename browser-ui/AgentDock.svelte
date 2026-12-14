<script>
  import { flushSync } from "svelte";
  import AgentQuestion from "./AgentQuestion.svelte";

  let { icons, mac } = $props();
  let snapshot = $state.raw();
  let away = $derived(snapshot?.tab && !snapshot.here ? snapshot.tab : null);
  let busy = $derived(snapshot?.phase !== "idle");

  export function render(next) { flushSync(() => { snapshot = next; }); }
</script>

{#snippet favicon(tab)}
  {#if tab?.favicon && /^(https?:|data:image\/)/.test(tab.favicon)}<img class="fav" alt="" src={tab.favicon}>
  {:else}<span class="fav-blank" aria-hidden="true">{@html icons.tab || ""}</span>{/if}
{/snippet}

{#snippet running()}
  {#if snapshot.others}<button type="button" class="dock-pill" data-act="openTasks" title="Show every task">+{snapshot.others} running</button>{/if}
{/snippet}

{#snippet chat()}
  {@render running()}<button type="button" class="dock-link" data-act="open">Open chat</button>
{/snippet}

{#snippet where()}
  {#if away}<span class="dock-where">{@render favicon(away)}<span>{away.title}</span></span>{/if}
{/snippet}

{#snippet showMe()}
  {#if away}<button type="button" class="dock-link" data-act="showMe">Show me</button>{/if}
{/snippet}

{#snippet stop()}
  <button type="button" class="stop" data-act="stop"><span class="sq"></span>Stop<kbd>Esc</kbd></button>
{/snippet}

<section id="dock" class="dock" class:asking={!!snapshot?.ask} class:paused={busy && !!snapshot?.paused} hidden>
  {#if snapshot?.ask}
    <div class="eyebrow">
      {@render favicon(snapshot.tab)}<span>{away ? `Waiting on the ${away.title} tab` : "The agent is waiting for you"}</span><span class="grow"></span>
      {#if snapshot.ask.kind !== "handoff"}{@render showMe()}{/if}{@render chat()}
    </div>
    {#key snapshot.ask.id}<AgentQuestion ask={snapshot.ask} {icons} {mac} />{/key}
  {:else if snapshot}
    <div class="dock-bar">
      {#if busy && snapshot.paused}
        <span class="node">{@html icons.pause}</span>
        <span class="dock-what">{snapshot.paused.long ? "Paused. Continue when you're done." : "Paused while you use this tab"}</span>
        {@render where()}<span class="vr"></span>
        <button type="button" class="dock-link primary" data-act="resume">{snapshot.paused.by === "takeover" ? "Hand back" : "Continue"}</button>
        {@render stop()}{@render chat()}
      {:else if busy}
        <span class="node busy">{@html icons.spinner}</span>
        {#if snapshot.task?.startedBg}
          <span class="dock-what">Started in the background</span><span class="vr"></span>
          {@render running()}<button type="button" class="dock-link" data-act="open">Show</button>
        {:else}
          <span class="dock-what shim">{snapshot.step ? snapshot.step[0].toUpperCase() + snapshot.step.slice(1) : "Working"}</span>
          {@render where()}<span class="vr"></span>
          <button type="button" class="dock-link" data-act="takeOver" title="Pause the agent and use its tab yourself">Take over</button>
          {@render stop()}{@render chat()}
        {/if}
      {:else}
        {@const issue = snapshot.runOutcome && snapshot.runOutcome.status !== "completed"}
        <span class="node ok" class:issue>{@html issue ? icons.warn : icons.check}</span>
        <span class="dock-what" role="status">{snapshot.dockText || snapshot.runOutcome?.label || "Done."}</span>{@render where()}<span class="vr"></span>
        {#if snapshot.runOutcome?.canResume}
          <button type="button" class="dock-link primary" data-act="continue">Resume</button>
        {/if}
        {@render showMe()}{@render chat()}
      {/if}
    </div>
  {/if}
</section>
