<script>
  import { flushSync } from "svelte";
  import { Toggle } from "bits-ui";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import History from "@lucide/svelte/icons/history";
  import Mic from "@lucide/svelte/icons/mic";
  import SlidersHorizontal from "@lucide/svelte/icons/sliders-horizontal";
  import Plus from "@lucide/svelte/icons/plus";
  import ShieldCheck from "@lucide/svelte/icons/shield-check";
  import SquarePen from "@lucide/svelte/icons/square-pen";
  import X from "@lucide/svelte/icons/x";
  import WindowControls from "./WindowControls.svelte";

  let { children, overlays, handlers, mac, icons } = $props();
  let state = $state.raw();
  let screen = $state.raw({});
  let view = $derived(screen.title);
  let context = $state.raw({});
  let voice = $state.raw({});
  let hasText = $state(false);
  let busy = $derived(state?.phase !== "idle");
  let chat = $derived(state?.chat);
  let title = $derived(view || chat?.title || "New task");
  let tab = $derived(busy ? state?.tab || state?.current : state?.current);
  let picked = $derived(context.target != null);
  let choice = $derived(picked ? context.entry : state?.current);
  let picking = $derived(!busy && Array.isArray(state?.tabGroups) && (state.tabGroups.length || picked));
  let unavailable = $derived(picking && picked && (!choice || choice.busy));
  let tabTitle = $derived((choice?.title || (picked ? "Tab unavailable" : "Current tab")) + (choice?.busy ? " (in use)" : ""));
  let tabLabel = $derived(picked ? tabTitle : "Current tab · " + tabTitle);
  let noComposer = $derived(!state || !!view || !!state.worker);
  let outcome = $derived(!view && !busy && state?.runOutcome?.status !== "completed" && state?.runOutcome);
  export function render(snapshot, activeView) {
    flushSync(() => { state = snapshot; screen = activeView; });
  }
  export function updateContext(value) { flushSync(() => { context = value; }); }
  export function updateInput(value) { flushSync(() => { hasText = !!value.trim(); }); }
  export function updateVoice(value) { flushSync(() => { voice = value; }); }

  function windowAction(action) { handlers.send("window", { action }); }
  function startDrag(event) {
    if (event.button === 0 && !event.target.closest("button")) windowAction(event.detail === 2 ? "maximize" : "dragWindow");
  }
  let start;
  function resize(event) {
    if (event.type === "pointerdown") {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      start = innerWidth + event.screenX;
    } else if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      handlers.send("agentWidth", { width: Math.round(start - event.screenX) });
    }
  }
  function resizeKey(event) {
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      handlers.send("agentWidth", { width: innerWidth + (event.key === "ArrowLeft" ? 16 : -16) });
    }
  }
  function menu(event) {
    event.stopPropagation();
    handlers.menu(event.currentTarget);
  }
</script>

{#snippet favicon(item)}
  {#if item?.favicon && /^(https?:|data:image\/)/.test(item.favicon)}
    <img class="fav" src={item.favicon} alt="">
  {:else}
    <span class="fav-blank" aria-hidden="true">{@html icons.tab || ""}</span>
  {/if}
{/snippet}

<section id="panel" hidden>
  <span id="resize-help" hidden>Drag or use arrow keys to resize. Double-click to reset.</span>
  <button id="agent-resize" aria-label="Resize agent sidebar" aria-describedby="resize-help"
    onpointerdown={resize} onpointermove={resize} onkeydown={resizeKey} ondblclick={() => handlers.send("agentWidth")}></button>
  <!-- svelte-ignore a11y_no_static_element_interactions (native title bar drag region) -->
  <header class="agent-head" onmousedown={startDrag}>
    <button id="chats" class="chat-title" title={title + " · Tasks and chats"} aria-haspopup="menu" disabled={!!state?.setup}
      class:attn={state?.tasks?.some(t => t.state === "needs" && !t.focused)} onclick={menu}>
      <span id="title">{title}</span>{#if !state?.setup}<ChevronDown />{/if}
    </button>
    <span class="grow"></span>
    <button id="new-chat" class="tb" title="New task" aria-label="New task" disabled={!chat?.rows.length} onclick={() => handlers.send("newTask")}><SquarePen /></button>
    <button id="agent-options" class="tb" title="Agent options" aria-label="Agent options" aria-haspopup="menu" hidden={noComposer} onclick={menu}><Ellipsis /></button>
    <WindowControls {mac} agent="open" title={`Hide agent (${state?.keys?.toggle || "Ctrl+J"})`}
      toggleAgent={() => handlers.send("close")} maximized={state?.maximized} action={windowAction} />
  </header>
  <div id="chat-error" class="run-status" role="status" hidden={!state?.chatError}>{state?.chatError || ""}</div>
  <div id="run-status" class="run-status" hidden={!outcome}>
    <span role="status">{outcome ? outcome.label + (outcome.unknownEffects ? " · Some action effects are unknown" : "") : ""}</span>
    {#if outcome?.canResume}
      <button type="button" class="btn-quiet solo" data-act="continue">Resume</button>
    {/if}
  </div>
  {@render children(state, screen)}
  <div id="worker-bar" class="worker-bar" hidden={!!view || !state?.worker}>
    <span class="wb-text">A worker of “{state?.worker?.parentTitle || "a task"}”</span>
    <button type="button" class="btn-quiet solo" data-fan-open={state?.worker?.parent}>Back to the task</button>
  </div>
  <form id="composer" class="composer" autocomplete="off" hidden={noComposer}>
    <div id="ctx-row" class="ctx-row">
      <button id="target-picker" class="ctx target-picker" type="button" aria-haspopup="menu" aria-controls="menu" aria-expanded="false"
        hidden={!picking} title={tabLabel} aria-label={"Target tab: " + tabLabel} data-picked={picked || undefined}
        onclick={menu} onkeydown={(e) => { if (e.key === "ArrowDown" && e.currentTarget.getAttribute("aria-expanded") !== "true") { e.preventDefault(); menu(e); } }}>
        <span class="target-label">Tab</span>{@render favicon(choice)}<span id="target-title">{tabTitle}</span><ChevronDown class="target-chevron" />
      </button>
      <span class="ctx" id="ctx" hidden={!!picking || !tab?.url}>{@render favicon(tab)}<span>{tab?.title || ""}</span></span>
      <span id="attached" class="attached">
        {#if context.research}
          <span class="ctx attached-chip research-chip"><span>Research</span><button type="button" class="ctx-x" data-research-off="" aria-label="Don't research"><X /></button></span>
        {/if}
        {#each state?.attached || [] as attachment (attachment.id)}
          <span class="ctx attached-chip" data-kind={attachment.kind}><span>{attachment.label}</span><button type="button" class="ctx-x" data-detach={attachment.id} aria-label={"Remove " + attachment.label}><X /></button></span>
        {/each}
      </span>
      <button id="takeover" type="button" class="tb-text" hidden={!busy || state?.ask?.kind === "handoff"}
        onclick={() => handlers.send(state.paused ? "resume" : "takeOver")}>{state?.paused ? "Hand back" : "Take over"}</button>
    </div>
    <div id="suggest" class="suggest" hidden={!state?.suggest?.length}>
      {#each state?.suggest || [] as text,i}<button type="button" class="sugg" data-suggest={i}>{text}</button>{/each}
    </div>
    <div id="history-note" class="history-note" hidden={!context.history || !context.note}>Sends the titles and addresses of pages you visited in the last 7 days that match your message.</div>
    <div class="agent-field">
      <div class="field">
        <div id="ghost" class="ghost" aria-hidden="true" hidden></div>
        <textarea id="input" rows="1" spellcheck="true" aria-label="Message the agent"
          placeholder={busy ? "Add to the task while it works" : chat?.rows.length ? "Ask a follow-up" : "Ask anything…"}></textarea>
      </div>
      <div id="voice-bar" class="voice-bar" role="status" hidden={!voice.status}>
        {#if voice.status}
          {@const st = voice.status}
          <div class="line" class:error={st.kind === "error"}>
            {#if st.kind === "listening" || st.kind === "finishing"}<span class="rec"></span><span>{st.text}…</span><kbd>Esc</kbd>
            {:else if st.kind === "countdown"}<span>{st.text} · <button type="button" class="link" data-voice-edit>Edit</button></span>
            {:else if st.kind === "error"}{@html icons.warn}<span>{st.text}{#if st.settings}{" "}<button type="button" class="link" data-settings={st.settings}>Open settings</button>{/if}</span>
            {:else}<span>{st.text}</span>{/if}
          </div>
          {#if st.notice}<div class="line notice">{@html icons.shield}<span>{st.notice}</span></div>{/if}
        {/if}
      </div>
      <div class="row">
        <button type="button" id="add-context" class="tb" aria-label="Add context" title="Add context" aria-haspopup="menu" onclick={menu}><Plus /></button>
        <Toggle.Root id="history-chip" class="ctx toggle" pressed={!!context.history} onPressedChange={() => handlers.toggleHistory()}
          title="Send the titles and addresses of recent pages that match your message"><History /><span>Recent history</span></Toggle.Root>
        <span class="grow"></span>
        <button id="stop" type="button" class="stop" title="Stop (Esc)" aria-label="Stop" hidden={!busy} onclick={() => handlers.send("stop")}><span class="sq"></span>Stop<kbd>Esc</kbd></button>
        <button id="mic" type="button" class="mic" aria-label="Talk" class:on={voice.on} aria-pressed={!!voice.on} title={voice.title}><Mic /></button>
        <button id="send" type="submit" class="send" aria-label="Send" disabled={!hasText || !!unavailable} hidden={busy && !hasText}><ArrowUp /></button>
        <button id="send-more" type="button" class="send-more" aria-label="More ways to send" aria-haspopup="menu" hidden={!hasText || !!unavailable} onclick={menu}><ChevronDown /></button>
      </div>
    </div>
    <div class="agent-options">
      <button id="agent-settings" type="button" class="tb" aria-haspopup="menu" aria-label="Agent settings" title="Agent settings" onclick={menu}><SlidersHorizontal /></button>
      <button id="model" type="button" class="model" aria-haspopup="menu" title={state?.provider ? state.provider.modelLabel + " · " + state.provider.account : "Model"} onclick={menu}><span>{state?.provider?.modelLabel || "Model"}</span><ChevronDown /></button>
      {#if state?.effort}<button id="effort" type="button" class="model" title="Reasoning effort" aria-haspopup="menu" onclick={menu}>{state.effort[0].toUpperCase() + state.effort.slice(1)}<ChevronDown /></button>{/if}
      <button id="access" type="button" class="model" title="Site permissions" aria-haspopup="menu" onclick={menu}><ShieldCheck />{state?.switches?.act === false ? "Read only" : "Auto"}<ChevronDown /></button>
    </div>
  </form>
  {@render overlays()}
</section>
