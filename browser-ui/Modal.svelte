<script lang="ts">
  import { Dialog } from "bits-ui";
  import type { Snippet } from "svelte";

  let { open = $bindable(false), id, title, titleId = id + "-heading", children, onCloseAutoFocus }: {
    open: boolean;
    id: string;
    title: string;
    titleId?: string;
    children: Snippet;
    onCloseAutoFocus?: (event: Event) => void;
  } = $props();

  let previousFocus: HTMLElement | null = null;
  function focusSafeAction(event: Event) {
    event.preventDefault();
    previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    document.getElementById(id)?.querySelector<HTMLElement>("[data-dialog-focus], button")?.focus();
  }

  function restoreFocus(event: Event) {
    onCloseAutoFocus?.(event);
    if (!event.defaultPrevented && previousFocus?.isConnected) {
      event.preventDefault();
      previousFocus.focus({ preventScroll: true });
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Overlay class="browser-modal-overlay" />
  <Dialog.Content {id} class="browser-modal" onOpenAutoFocus={focusSafeAction} onCloseAutoFocus={restoreFocus}>
    <Dialog.Title id={titleId} level={2}>{title}</Dialog.Title>
    {@render children()}
  </Dialog.Content>
</Dialog.Root>
