<script>
  import { flushSync } from "svelte";
  import { Progress, Tooltip } from "bits-ui";
  import Download from "@lucide/svelte/icons/download";
  import RotateCw from "@lucide/svelte/icons/rotate-cw";
  import Modal from "./Modal.svelte";

  let { send } = $props();
  let update = $state.raw();
  let open = $state(false);
  let confirm = $state(false);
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
  let summary = $derived(update && ({
    unsupported: update.unavailable,
    idle: update.error ? "" : update.checked ? "Browser is up to date." : "",
    checking: "Checking for updates…",
    available: `Browser ${update.next} is available.`,
    downloading: `Downloading Browser ${update.next} (${update.percent}%)…`,
    ready: confirm ? "Browser will reopen with your saved tabs. Running tasks will stop." : "Restart now, or the update installs when you quit.",
    installing: "Installing the update…",
  })[update.status]);
  let action = $derived(update && ({
    idle: "Check for updates",
    available: "Download",
    ready: confirm ? "Restart" : "Restart to update",
  })[update.status]);

  export function render(snapshot) {
    update = snapshot;
    if (update?.status !== "ready") confirm = false;
  }

  export function isOpen() { return open; }

  export function show(shouldConfirm = false) {
    flushSync(() => {
      open = true;
      confirm = shouldConfirm;
    });
    document.getElementById("updates-close")?.focus();
  }

  function updateRowAction() {
    if (update?.status === "available") send("downloadUpdate");
    else if (update?.status === "ready") show(true);
    else if (update?.status === "idle" && update.error) show();
  }

  function updateAction() {
    if (update?.status === "idle") send("checkUpdate");
    else if (update?.status === "available") send("downloadUpdate");
    else if (update?.status === "ready" && confirm) send("restartForUpdate");
    else if (update?.status === "ready") show(true);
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

<Modal id="updates" titleId="updates-title" bind:open
  title={confirm ? `Restart to install ${update?.next}?` : "Browser updates"}>
  <p id="updates-version">Browser {update?.current}</p>
  <p id="updates-summary" aria-live="polite">{summary}</p>
  <p id="updates-notes" hidden={!update?.notes || confirm}>{update?.notes}</p>
  <p id="updates-error" role="alert" hidden={!update?.error}>{update?.error}</p>
  <div class="update-actions">
    <button id="updates-close" type="button" onclick={() => { open = false; }}>{confirm ? "Cancel" : "Close"}</button>
    <button id="updates-action" type="button" hidden={!action} onclick={updateAction}>{action}</button>
  </div>
</Modal>
