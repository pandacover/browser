<script>
  import { Command } from "bits-ui";
  import { flushSync } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import SearchX from "@lucide/svelte/icons/search-x";

  let { choose, tabIcon, chip, mac } = $props();
  let items = $state.raw([]);
  let selected = $state(0);
  let empty = $state("");
  const brokenFavicons = new SvelteSet();

  export function update(next, index, message) {
    flushSync(() => {
      items = next;
      selected = index;
      empty = message;
    });
  }

  export function select(index) {
    flushSync(() => { selected = index; });
  }

  function activate(event, item, background = false) {
    event.preventDefault();
    event.stopPropagation();
    if (event.button === 0) choose(item, background);
  }
</script>

<Command.Root value={String(selected)} shouldFilter={false} disableInitialScroll disablePointerSelection vimBindings={false}>
  {#snippet child({ props })}
    <div {...props} class="command-results">
      <Command.List>
        {#snippet child({ props: listProps })}
          <ul {...listProps} id="results">
            {#each items as item, index}
              {#if item.group && (index === 0 || item.group !== items[index - 1].group)}
                <li class="group" role="presentation">{item.group}</li>
              {/if}
              <Command.Item id={"result-" + index} value={String(index)} forceMount>
                {#snippet child({ props: itemProps })}
                  <li {...itemProps} class="result" class:selected={selected === index}
                    onmousedown={(event) => activate(event, item)}>
                    <span class="icon">
                      {#if item.favicon && !brokenFavicons.has(item.favicon)}
                        <img src={item.favicon} alt="" onerror={() => brokenFavicons.add(item.favicon)}>
                      {:else}
                        {@html item.icon || tabIcon}
                      {/if}
                    </span>
                    <span class="label">{item.label}</span>
                    <span class="detail">{item.detail !== item.label ? item.detail || "" : ""}</span>
                    {#if item.keys?.length}
                      <span class="keys">{#each item.keys as key}<kbd>{chip(key)}</kbd>{/each}</span>
                    {:else if item.hint}
                      <span class="hint">{item.hint}</span>
                    {/if}
                    {#if item.kind === "ask"}
                      <button type="button" class="alt-action" tabindex="-1" title={mac ? "⌥↵" : "Alt+Enter"}
                        onmousedown={(event) => activate(event, item, true)}>Run in the background</button>
                    {/if}
                    <span class="enter-hint"><span class="verb">{item.verb}</span><kbd>Enter</kbd></span>
                  </li>
                {/snippet}
              </Command.Item>
            {:else}
              {#if empty}
                <li class="empty" role="presentation"><SearchX aria-hidden="true" /><span role="status">{empty}</span></li>
              {/if}
            {/each}
          </ul>
        {/snippet}
      </Command.List>
    </div>
  {/snippet}
</Command.Root>
