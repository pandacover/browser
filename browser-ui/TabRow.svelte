<script>
  import { Toggle } from "bits-ui";

  let { id, keys, send } = $props();
  let row = $state.raw({});
  let element;
  let failedIcon = $state();
  let step = $derived(!row.agent ? "" : row.agent.state === "needs" ? "Agent needs your OK"
    : row.agent.state === "paused" ? "Agent paused" : `Agent · ${row.agent.step || "working"}`);

  export function node() { return element; }

  export function update(next, animate) {
    // Host snapshots include navigation state and timestamps that don't
    // affect the row. Avoid invalidating every tab on each activation.
    if (row.title === next.title && row.favicon === next.favicon &&
        row.active === next.active && row.splitPartner === next.splitPartner && row.split === next.split &&
        row.task === next.task && row.agent === next.agent && row.inactive === next.inactive &&
        row.loading === next.loading && row.newTab === next.newTab && !!row.aging === !!next.aging &&
        row.pinned === next.pinned && row.unloaded === next.unloaded && row.awayFromPin === next.awayFromPin &&
        row.audible === next.audible && row.muted === next.muted && row.color === next.color) return;
    if (animate && next.agent && !row.agent) {
      element.classList.add("grow-in");
    } else if (!next.agent) {
      element.classList.remove("grow-in");
    }
    row = next;
  }
</script>

<div class="tab tab-row" role="tab" bind:this={element} data-id={id} aria-selected={row.active}
  onanimationend={(event) => { if (event.target === element) element.classList.remove("grow-in"); }}
  tabindex={row.active ? 0 : -1} aria-label={row.title} aria-haspopup="menu"
  class:active={row.active} class:agent-tab={row.task} class:split-partner={row.splitPartner}
  class:in-split={row.split} class:loading={row.loading && !row.newTab} class:inactive={row.inactive}
  class:aging={row.aging} class:pinned={row.pinned} class:unloaded={row.unloaded}
  class:away={row.awayFromPin && !row.unloaded} class:audible={row.audible} class:muted={row.muted}
  class:blank={row.newTab} class:agent={!!row.agent} class:needs={row.agent?.state === "needs"}
  class:paused={row.agent?.state === "paused"}
  data-colored={row.color ? "" : undefined} style:--tab-color={row.color || undefined}
  title={row.inactive ? row.title + "\n(Inactive tab)" : row.title}
  {...{"aria-description": row.inactive ? "Inactive tab" : undefined}}>
  <span class="tab-icon">
    <img class="favicon" class:missing={!row.favicon || failedIcon === row.favicon} src={row.favicon || undefined}
      alt="" draggable="false" onerror={() => { failedIcon = row.favicon; }} onload={() => { failedIcon = undefined; }}>
    <svg class="spinner" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>
    <!-- The agent works in this tab: a gradient ring turns around its icon. -->
    <svg class="arc" viewBox="0 0 24 24"><rect class="track" x=".75" y=".75" width="22.5" height="22.5" rx="7.25"/><rect class="run" x=".75" y=".75" width="22.5" height="22.5" rx="7.25" pathLength="100"/></svg>
  </span>
  <span class="tab-text">
    <span class="tab-title">{row.title}</span>
    <span class="tab-sub"><span class="tab-sub-text">{step}</span></span>
  </span>
  <span class="tab-split" title={keys("In split view (Ctrl+\\)")}>
    <svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10"/></svg>
  </span>
  <!-- A pinned tab that left its own page. -->
  <button class="tab-home" title="Back to the pinned page" tabindex="-1">
    <svg viewBox="0 0 16 16"><path d="M6.25 4.25L3 7.5l3.25 3.25M3.5 7.5h6a3 3 0 0 1 0 6H8"/></svg>
    <span>Back</span>
  </button>
  <Toggle.Root class="tab-audio" title={row.muted ? "Unmute tab" : "Mute tab"} aria-label={row.muted ? "Unmute tab" : "Mute tab"} tabindex="-1"
    bind:pressed={() => !!row.muted, () => send("toggleMute", { id })}>
    <svg class="sound-icon" viewBox="0 0 16 16"><path d="M2.75 6.25v3.5h2.5L8.5 12.5v-9L5.25 6.25zM10.75 5.75a3.2 3.2 0 0 1 0 4.5M12.5 4a5.6 5.6 0 0 1 0 8"/></svg>
    <svg class="muted-icon" viewBox="0 0 16 16"><path d="M2.75 6.25v3.5h2.5L8.5 12.5v-9L5.25 6.25zM10.75 6.25l3 3.5M13.75 6.25l-3 3.5"/></svg>
  </Toggle.Root>
  <!-- Shown on hover (and on the active tab), with ⋯ and close. -->
  <button class="tab-unsplit" title="Separate split view" aria-label="Separate split view" tabindex="-1">
    <svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="5" height="10" rx="1.5"/><rect x="9.25" y="3" width="5" height="10" rx="1.5"/></svg>
  </button>
  <Toggle.Root class="tab-pin" title={row.pinned ? "Unpin tab" : "Pin tab"} aria-label={row.pinned ? "Unpin tab" : "Pin tab"} tabindex="-1"
    bind:pressed={() => !!row.pinned, () => send(row.pinned ? "unpin" : "pin", { id })}>
    <svg class="pin-icon" viewBox="0 0 24 24"><path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>
    <svg class="unpin-icon" viewBox="0 0 24 24"><path d="M12 17v5M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89M2 2l20 20M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/></svg>
  </Toggle.Root>
  <button class="tab-more" title="Tab menu" aria-label="Tab menu" aria-haspopup="menu" tabindex="-1">
    <svg viewBox="0 0 16 16"><path d="M3.75 8h.01M8 8h.01M12.25 8h.01" stroke-width="2.3"/></svg>
  </button>
  <button class="tab-close" title={keys(row.pinned ? "Unload tab (Ctrl+W)" : "Close tab (Ctrl+W)")} aria-label={row.pinned ? "Unload tab" : "Close tab"} tabindex="-1">
    <svg viewBox="0 0 16 16"><path d="M4.75 4.75l6.5 6.5M11.25 4.75l-6.5 6.5"/></svg>
  </button>
</div>
