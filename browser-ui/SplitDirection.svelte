<script>
  import { DropdownMenu } from "bits-ui";
  import { flushSync } from "svelte";

  let { choose, close, separate } = $props();
  let visible = $state(false);
  let canSeparate = $state(false);
  let menu = $state(null);

  export function show(next, maySeparate = false, keyboard = false) {
    flushSync(() => { visible = next; canSeparate = maySeparate; });
    if (next && keyboard) focusItem();
    else if (next && menu?.contains(document.activeElement)) document.activeElement.blur();
  }

  function focusItem(last = false) {
    const items = menu?.querySelectorAll("[role=menuitem]");
    (last ? items?.[items.length - 1] : items?.[0])?.focus();
  }

  function enterMenu(event) {
    if (!visible || menu?.contains(document.activeElement)) return;
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    focusItem(event.key === "ArrowUp" || event.key === "End");
  }

  function select(event, action) {
    event.preventDefault();
    action();
  }
</script>

<svelte:window onkeydown={enterMenu} />

<DropdownMenu.Root open={visible} onOpenChange={(open) => { if (!open) close(); }}>
  <DropdownMenu.ContentStatic bind:ref={menu} id="split-side" aria-label="Split view" preventScroll={false}
    onOpenAutoFocus={(event) => event.preventDefault()} onCloseAutoFocus={(event) => event.preventDefault()}>
    <DropdownMenu.Item textValue="Split left" onSelect={(event) => select(event, () => choose("left"))}>
      {#snippet child({ props })}
        <button {...props} type="button" data-split-side="left">
          <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10M4.75 6v4"/></svg>
          Split left
        </button>
      {/snippet}
    </DropdownMenu.Item>
    <DropdownMenu.Item textValue="Split right" onSelect={(event) => select(event, () => choose("right"))}>
      {#snippet child({ props })}
        <button {...props} type="button" data-split-side="right">
          <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10M11.25 6v4"/></svg>
          Split right
        </button>
      {/snippet}
    </DropdownMenu.Item>
    {#if canSeparate}
      <DropdownMenu.Item textValue="Unsplit" onSelect={(event) => select(event, separate)}>
        {#snippet child({ props })}
          <button {...props} id="split-side-separate" type="button">
            <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="3" width="5" height="10" rx="1.5"/><rect x="9.25" y="3" width="5" height="10" rx="1.5"/></svg>
            Unsplit
          </button>
        {/snippet}
      </DropdownMenu.Item>
    {/if}
  </DropdownMenu.ContentStatic>
</DropdownMenu.Root>
