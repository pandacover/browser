<script lang="ts">
  import { Dialog } from "bits-ui";
  import ListMinus from "@lucide/svelte/icons/list-minus";
  import RefreshCw from "@lucide/svelte/icons/refresh-cw";
  import Trash from "@lucide/svelte/icons/trash-2";
  import type { Snippet } from "svelte";

  let { open = $bindable(false), id, title, titleId = id + "-heading", description, icon, children, onCloseAutoFocus }: {
    open: boolean;
    id: string;
    title: string;
    titleId?: string;
    description?: string;
    icon?: "delete" | "remove" | "update";
    children: Snippet;
    onCloseAutoFocus?: (event: Event) => void;
  } = $props();

  const icons = { delete: Trash, remove: ListMinus, update: RefreshCw };
  let Icon = $derived(icon && icons[icon]);
  let previousFocus: HTMLElement | null = null;
  function focusSafeAction(event: Event) {
    event.preventDefault();
    previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const dialog = document.getElementById(id);
    // Prefer the explicit safe choice even when a link or another button precedes it.
    const safe = dialog?.querySelector<HTMLElement>("[data-dialog-focus]:not(:disabled)");
    (safe ?? dialog?.querySelector("button:enabled:not([hidden])") ?? dialog)?.focus();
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
  <Dialog.Content {id} class="browser-modal" data-kind={icon} onOpenAutoFocus={focusSafeAction} onCloseAutoFocus={restoreFocus}>
    {#if Icon}
      <div class="dialog-icon" aria-hidden="true"><Icon /></div>
    {/if}
    <Dialog.Title class="dialog-title" id={titleId} level={2}>{title}</Dialog.Title>
    {#if description}<Dialog.Description class="dialog-description">{description}</Dialog.Description>{/if}
    {@render children()}
  </Dialog.Content>
</Dialog.Root>
