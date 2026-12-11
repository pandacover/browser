<script>
  import { Command } from "bits-ui";
  import { flushSync } from "svelte";

  let { menuTarget = false } = $props();
  let items = $state.raw([]);
  let index = $state(0);
  let icon = $state.raw();
  let parts = $state.raw([]);

  export function renderMenu(list, selected, renderIcon) {
    icon = renderIcon;
    flushSync(() => { items = list; index = selected; });
  }

  export function renderChips(text, mentions) {
    const next = [];
    let at = 0;
    for (const { start, end } of [...mentions].sort((first, second) => first.start - second.start)) {
      next.push({ plain: text.slice(at, start) }, { mark: text.slice(start, end) });
      at = end;
    }
    next.push({ plain: text.slice(at) + "\u200b" });
    flushSync(() => { parts = next; });
  }
</script>

{#if menuTarget}
  <Command.Root value={String(index)} shouldFilter={false} disableInitialScroll disablePointerSelection vimBindings={false}>
    <Command.List aria-label="Composer suggestions">
      {#each items as item, i}
        {#if item.group && (i === 0 || items[i - 1].group !== item.group)}<div class="cmh" role="presentation">{item.group}</div>{/if}
        <Command.Item value={String(i)} forceMount>
          {#snippet child({ props })}
            <button {...props} type="button" class="cmi" class:sel={index === i} tabindex="-1" data-i={i}>
              <span class="ci">{@html icon(item)}</span><span class="cl">{item.label}</span><span class="cs">{item.sub}</span>
            </button>
          {/snippet}
        </Command.Item>
      {/each}
    </Command.List>
  </Command.Root>
{:else}
  {#each parts as part}{#if part.mark !== undefined}<mark>{part.mark}</mark>{:else}{part.plain}{/if}{/each}
{/if}
