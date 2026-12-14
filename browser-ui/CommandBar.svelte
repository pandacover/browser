<script>
  import { flushSync, onMount } from "svelte";
  import AtSign from "@lucide/svelte/icons/at-sign";
  import initialize from "./command-controller.js";

  import AppearanceEditor from "./AppearanceEditor.svelte";
  import SidebarDialog from "./SidebarDialog.svelte";
  import SplitDirection from "./SplitDirection.svelte";
  import CommandResults from "./CommandResults.svelte";

  let view;
  let directions;
  let dialog;
  let controller;
  let appearance = $state.raw(null);
  let editor = $state();
  function showAppearance(message) {
    if (message?.type === "appearanceError") editor?.reportError(message);
    else if (message?.type === "wallpaper") editor?.receiveImage(message);
    else flushSync(() => { appearance = message; });
  }
  let icon = $state("");
  let mac = $state(false);
  let keyLabel = $state((key) => key);
  onMount(() => {
    initialize(view, directions, dialog, showAppearance, (value) => {
      controller = value;
      icon = value.icon;
      mac = value.mac;
      keyLabel = value.keyLabel;
    });
  });
</script>

<!-- Floats over the page (Ctrl+T / Ctrl+L) in its own popup window. The host sizes the
     window to #box, and only shows it once this page has drawn what it was opened with. -->
<div id="box">
  {#if appearance}
    {#key appearance.token}<AppearanceEditor bind:this={editor} session={appearance} />{/key}
  {/if}
  <SidebarDialog bind:this={dialog} />
  <SplitDirection bind:this={directions} choose={(side) => controller.chooseSide(side)}
    close={() => controller.closePicker()} separate={() => controller.unsplit()} />
  <h1 id="split-preview-heading" hidden>Choose a tab</h1>
  <form id="form" autocomplete="off">
    <svg class="lead" viewBox="0 0 16 16"><circle cx="7.25" cy="7.25" r="4.5"/><path d="M10.5 10.5L13.5 13.5"/></svg>
    <div class="cmd-field">
      <div id="cmd-ghost" class="cmd-ghost" aria-hidden="true" hidden></div>
      <input id="query" role="combobox" aria-expanded="false" aria-controls="results" aria-autocomplete="list" type="text" spellcheck="false" placeholder="Search, go to a site, ask the agent, or run an action" aria-label="Search, go to a site, ask the agent, or run an action">
    </div>
    <button id="tag-tab" type="button" title="Tag a tab (@)" aria-label="Tag a tab"><AtSign size={17} /></button>
    <button id="mic" type="button" class="mic" aria-label="Talk to the agent" aria-pressed="false"><svg viewBox="0 0 16 16"><rect x="5.75" y="2" width="4.5" height="7.5" rx="2.25"/><path d="M3.5 7.75a4.5 4.5 0 0 0 9 0M8 12.25V14"/></svg></button>
    <button id="split-cancel" type="button" hidden>Cancel</button>
    <button id="split-separate" type="button" hidden disabled>Unsplit</button>
  </form>
  <div id="voice-bar" class="voice-bar" role="status" hidden></div>
  <CommandResults bind:this={view} tabIcon={icon} {mac} chip={keyLabel}
    choose={(item, background) => controller.choose(item, background)}
 />
</div>
