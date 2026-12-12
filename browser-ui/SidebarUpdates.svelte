<script>
  import { Progress, Tooltip } from "bits-ui";
  import Download from "@lucide/svelte/icons/download";
  import RotateCw from "@lucide/svelte/icons/rotate-cw";

  let { send } = $props();
  let update = $state.raw();
  let label = $derived(update && ({
    idle: update.error ? "Update failed" : "",
    available: `Browser ${update.next} is out`,
    downloading: `Downloading ${update.percent}%`,
    ready: "Update ready",
    installing: "Restarting…",
  })[update.status]);
  let detail = $derived(update && ({
    idle: "Browser update details",
    available: `Download Browser ${update.next}`,
    downloading: `Downloading Browser ${update.next} (${update.percent}%)`,
    ready: `Restart to install Browser ${update.next}`,
    installing: `Installing Browser ${update.next}`,
  })[update.status]);
  export function render(snapshot) { update = snapshot; }

  export function show(confirm = false) {
    send("openUpdates", { confirm });
  }

  function updateRowAction() {
    if (update?.status === "available") send("downloadUpdate");
    else if (update?.status === "ready") show(true);
    else if (update?.status === "idle" && update.error) show();
  }
</script>

<div id="update-control" hidden={!label}>
  <Tooltip.Provider delayDuration={250}>
    <Tooltip.Root>
      <Tooltip.Trigger id="update-row" aria-label={detail}
        aria-disabled={update?.status === "installing" || update?.status === "downloading"}
        aria-busy={update?.status === "installing" || update?.status === "downloading"} onclick={updateRowAction}>
        <span id="update-icon" aria-hidden="true" style:--update-percent={update?.percent}>
          {#if update?.status === "available"}<Download size={16} />
          {:else if update?.status === "downloading"}
            <Progress.Root value={update.percent} aria-label={detail}>
              <svg viewBox="0 0 16 16"><circle class="update-track" cx="8" cy="8" r="6"/><circle class="update-progress" cx="8" cy="8" r="6" pathLength="100" transform="rotate(-90 8 8)"/></svg>
            </Progress.Root>
          {:else}<RotateCw size={16} />{/if}
        </span>
        <span id="update-label">{label}</span>
      </Tooltip.Trigger>
      <Tooltip.Content id="update-popover" side="top" align="start" sideOffset={6}>
        <strong id="update-detail">{detail}</strong>
        <p id="update-notes">{update?.notes}</p>
        <p id="update-help">{update?.error || (update?.status === "ready" ? "Also installs when you quit." : "")}</p>
      </Tooltip.Content>
    </Tooltip.Root>
  </Tooltip.Provider>
</div>
