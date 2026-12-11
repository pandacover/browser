<script>
  import { Dialog } from "bits-ui";
  import { flushSync } from "svelte";
  let { id, title, children, dismiss } = $props();
  let open = $state(false);

  export function show(next) { flushSync(() => { open = next; }); }
  const prevent = (event) => event.preventDefault();
</script>

<Dialog.Root {open} onOpenChange={(next) => { if (!next) dismiss(); }}>
  <Dialog.Content forceMount onOpenAutoFocus={prevent} onCloseAutoFocus={prevent}
    onInteractOutside={prevent} preventScroll={false}>
    {#snippet child({ props })}
      <div {...props} {id} class="sheet" aria-label={title} hidden={!open}>
        {@render children?.()}
      </div>
    {/snippet}
  </Dialog.Content>
</Dialog.Root>
