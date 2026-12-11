<script lang="ts">
  import { flushSync, onMount } from "svelte";
  import { connectSurface, post } from "./bridge";

  let sidebar = $state("docked");
  let label = $derived(sidebar === "peek" ? "Keep sidebar open" : sidebar === "hidden" ? "Show sidebar" : "Hide sidebar");
  const shortcut = /^Mac/.test(navigator.platform) ? "⌘S" : "Ctrl+S";

  onMount(() => {
    const disconnect = connectSurface<{ sidebar?: string; chromeColor?: string }>(({ sidebar: next, chromeColor }) => {
      if (!next) return;
      flushSync(() => { sidebar = next; });
      document.documentElement.style.setProperty("--chrome-background", chromeColor || "");
    });
    post({ cmd: "ready" });
    return disconnect;
  });

  function onKey(event: KeyboardEvent) {
    if (event.key === "F5" && event.ctrlKey && event.shiftKey) {
      event.preventDefault();
      post({ cmd: "reloadUi" });
    }
  }
</script>

<svelte:window onkeydown={onKey} />
<button id="sidebar-toggle" type="button" aria-label={label} title={label + " (" + shortcut + ")"}
  aria-expanded={sidebar !== "hidden"} onclick={() => post({ cmd: "toggleSidebar" })}>
  <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2.25"/><path d="M6 2.75v10.5"/></svg>
</button>
