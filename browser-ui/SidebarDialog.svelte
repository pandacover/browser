<script>
  import { flushSync } from "svelte";
  import Modal from "./Modal.svelte";
  import { post } from "./bridge";

  let space = $state.raw(null);
  let update = $state.raw(null);
  let confirm = $state(false);
  let open = $state(false);
  let deleting = $state(false);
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

  export function show(message) {
    flushSync(() => {
      deleting = false;
      space = message?.space;
      update = message?.update;
      confirm = !!message?.confirm && update?.status === "ready";
      open = !!message;
    });
  }

  export function refresh(snapshot) {
    update = snapshot;
    if (update.status !== "ready") confirm = false;
  }

  function updateAction() {
    if (update?.status === "idle") post({ cmd: "checkUpdate" });
    else if (update?.status === "available") post({ cmd: "downloadUpdate" });
    else if (update?.status === "ready" && confirm) post({ cmd: "restartForUpdate" });
    else if (update?.status === "ready") {
      confirm = true;
      document.getElementById("updates-close")?.focus();
    }
  }

  function deleteSpace() {
    if (deleting || !space) return;
    deleting = true;
    post({ cmd: "confirmDeleteSpace", space: space.id });
  }

  function dismiss(next) {
    if (!next) post({ cmd: "close" });
  }
</script>

{#if open}
  <Modal id={space ? "delete-space" : "updates"} titleId={space ? "delete-space-heading" : "updates-title"}
    bind:open={() => open, dismiss} onCloseAutoFocus={(event) => event.preventDefault()}
    icon={space ? "delete" : "update"}
    description={space ? "Its tabs will move to the archive. Saved passwords will be listed under Unassigned." : undefined}
    title={space ? `Delete “${space.name}”?` : confirm ? `Restart to install ${update.next}?` : "Browser updates"}>
    {#if space}
      <div class="actions">
        <button type="button" data-dialog-focus onclick={() => post({ cmd: "close" })}>Cancel</button>
        <button type="button" class="primary" value="delete" disabled={deleting} onclick={deleteSpace}>Delete space</button>
      </div>
    {:else}
      <p id="updates-version">Browser {update?.current}</p>
      <p id="updates-summary" aria-live="polite">{summary}</p>
      <p id="updates-notes" hidden={!update?.notes || confirm}>{update?.notes}</p>
      <p id="updates-error" role="alert" hidden={!update?.error}>{update?.error}</p>
      <div class="actions">
        <button id="updates-close" data-dialog-focus type="button" onclick={() => { post({ cmd: "close" }); }}>{confirm ? "Cancel" : "Close"}</button>
        <button id="updates-action" class="primary" type="button" hidden={!action} onclick={updateAction}>{action}</button>
      </div>
    {/if}
  </Modal>
{/if}
