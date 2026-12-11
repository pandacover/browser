<script>
  import { Collapsible } from "bits-ui";
  import { flushSync } from "svelte";
  import ResearchOutput from "./ResearchOutput.svelte";
  import AgentStep from "./AgentStep.svelte";
  import AgentQuestion from "./AgentQuestion.svelte";

  let { icons, toggle, mac } = $props();
  let blocks = $state.raw([]);
  let element;

  export function render(next) {
    const prior = new Set(blocks.map((block) => block.key));
    const atBottom = element.scrollHeight - element.scrollTop - element.clientHeight < 40;
    flushSync(() => { blocks = next; });
    let index = 0;
    for (const child of element.children) {
      const block = next[index++];
      if (block && !prior.has(block.key) && block.enter !== false) child.classList.add("enter");
    }
    if (atBottom) element.scrollTop = element.scrollHeight;
  }
</script>

{#snippet item(row)}
  {#if row.data}
    <ResearchOutput row={row.id} data={row.data} markdown={row.markdown} canOpen={row.canOpen} fileIcon={icons.file} />
  {:else if row.step}
    <AgentStep row={row.step} workersOpen={row.workersOpen} {icons} toggleWorkers={(open) => toggle("workers", row.id, open)} />
  {:else}
    {@html row.html}
  {/if}
{/snippet}

<div id="transcript" class="transcript" role="log" aria-live="polite" hidden bind:this={element}>
  {#each blocks as block (block.key)}
    {#if block.kind === "steps"}
      <Collapsible.Root open={!block.folded} onOpenChange={(open) => toggle("steps", block.key, open)}
        class={"steps" + (block.folded ? " folded" : "")}>
        <Collapsible.Trigger class="steps-head" data-fold={block.key} title={block.stats || undefined}>
          {#if block.active}
            <span class="spin">{@html icons.spinner}</span>Working
          {:else}
            {@html icons.check}<span class="num">{block.label}</span>{@html block.folded ? icons.right : icons.chev}
          {/if}
        </Collapsible.Trigger>
        <Collapsible.Content forceMount>
          {#snippet child({ props })}
            <div {...props} hidden={false} class="step-contents">{#each block.body as row (row.id)}{@render item(row)}{/each}</div>
          {/snippet}
        </Collapsible.Content>
      </Collapsible.Root>
    {:else if block.kind === "quiet"}
      <Collapsible.Root class="quiet" open={block.open} onOpenChange={(open) => toggle("quiet", block.id, open)}>
        <Collapsible.Trigger class="quiet-row" data-quiet={block.id}>
          {@html icons.clock}<span>{block.text}</span>
        </Collapsible.Trigger>
        <Collapsible.Content forceMount>
          {#snippet child({ props })}<div {...props} class="quiet-detail" hidden={!block.open}>{block.detail}</div>{/snippet}
        </Collapsible.Content>
      </Collapsible.Root>
    {:else if block.kind === "note"}
      <Collapsible.Root class="flag-note" open={block.open} onOpenChange={(open) => toggle("note", block.id, open)}>
        <div class="flag-head">
          {@html icons.shield}<span class="flag-text">{block.text}</span>
          <Collapsible.Trigger class="link" data-show={block.id}>{block.open ? "Hide" : "Show"}</Collapsible.Trigger>
        </div>
        <Collapsible.Content forceMount>
          {#snippet child({ props })}<div {...props} class="flag-detail" hidden={!block.open}>{block.detail}</div>{/snippet}
        </Collapsible.Content>
      </Collapsible.Root>
    {:else if block.kind === "file"}
      <div class="files-alone">{@render item(block.file)}</div>
    {:else if block.kind === "ask"}
      <AgentQuestion ask={block.ask} {icons} {mac} />
    {:else if block.kind === "message"}
      <div class="msg-agent" class:partial={block.enter === false}>{@html block.body}</div>
    {:else if block.kind === "user"}
      <div class="msg-user-wrap">
        <div class="msg-user">{block.text}</div>
        {#if block.chips.length}
          <div class="msg-chips">
            {#each block.chips as chip}
              <span class="mchip" data-kind={chip.kind}>{chip.label}</span>
            {/each}
          </div>
        {/if}
        <div class="msg-acts">
          <button type="button" class="save-prompt" data-save={block.id}>Save as prompt</button>
          <button type="button" class="save-prompt" data-repeat={block.id}>Repeat…</button>
        </div>
      </div>
    {:else}
      {@html block.html}
    {/if}
  {/each}
</div>
