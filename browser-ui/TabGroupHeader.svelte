<script>
  import { Toggle } from "bits-ui";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";

  let { name, collapse, menu } = $props();
  let description = $state.raw({ folded: false, count: 0, active: false });
  let header;
  let more;
  let countLabel = $derived(`${description.count} ${description.count === 1 ? "tab" : "tabs"}`);

  export function node() { return header; }
  export function update(next) { description = next; }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions (The same menu is available from the labeled button.) -->
<div class="tab-group-header" data-tab-group={name} data-active={description.active ? "" : undefined} bind:this={header}
  oncontextmenu={(event) => { event.preventDefault(); menu(more, true); }}>
  <Toggle.Root class="tab-group-toggle" aria-label={"Tab group: " + name} aria-expanded={!description.folded}
    {...{"aria-description": countLabel}} title={(description.folded ? "Expand " : "Collapse ") + name}
    bind:pressed={() => description.folded, collapse}>
    <ChevronDown class="group-chevron" aria-hidden="true" />
    <span class="tab-group-name">{name}</span><span class="tab-group-count" aria-hidden="true">{description.count}</span>
  </Toggle.Root>
  <button type="button" class="tab-group-menu" aria-haspopup="menu" aria-expanded="false"
    aria-label={"Actions for " + name} bind:this={more} onclick={() => menu(more, false)}>
    <Ellipsis size={16} />
  </button>
</div>
