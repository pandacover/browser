<script lang="ts">
  import { Toggle } from "bits-ui";
  import PanelRight from "@lucide/svelte/icons/panel-right";
  import Minus from "@lucide/svelte/icons/minus";
  import Square from "@lucide/svelte/icons/square";
  import Copy from "@lucide/svelte/icons/copy";
  import X from "@lucide/svelte/icons/x";

  let { agent, title, toggleAgent, maximized, action, mac = false }: {
    agent: "off" | "open" | "busy" | "attn";
    title: string;
    toggleAgent: () => void;
    mac?: boolean;
    maximized?: boolean;
    action: (command: "minimize" | "maximize" | "close") => void;
  } = $props();
</script>

<div class="window-actions">
  <Toggle.Root id="agent-button" class="tb" data-agent={agent} {title} aria-label="Agent"
    {...{ "aria-description": agent === "busy" ? "Working" : agent === "attn" ? "Needs you" : "" }}
    pressed={agent === "open"} onPressedChange={toggleAgent}>
    <PanelRight />
    <span class="pulse" aria-hidden="true"></span>
  </Toggle.Root>
  {#if !mac}
    <div id="window-controls">
      <button id="win-min" class="tb" title="Minimize" aria-label="Minimize" onclick={() => action("minimize")}><Minus /></button>
      <button id="win-max" class="tb" title={maximized ? "Restore" : "Maximize"} aria-label={maximized ? "Restore" : "Maximize"} onclick={() => action("maximize")}>
        {#if maximized}<Copy />{:else}<Square />{/if}
      </button>
      <button id="win-close" class="tb" title="Close" aria-label="Close window" onclick={() => action("close")}><X /></button>
    </div>
  {/if}
</div>
