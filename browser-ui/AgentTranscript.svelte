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
    <button class="file-chip" data-file={row.file.file} disabled={!row.known}>
      <span class="fico">{@html icons.file}</span>
      <span class="ft"><span class="fname">{row.file.text}</span><small>{row.file.detail}</small></span>
    </button>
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
    {:else if block.kind === "thinking"}
      <div class="thinking"><span class="dot"></span><span class="shim">{block.text}</span></div>
    {:else if block.kind === "info"}
      {@const row = block.row}
      {#if row.kind === "note"}
        <div class="divider-note">{row.text}</div>
      {:else if row.kind === "notice"}
        <div class="notice" class:offer={!!row.link}>{@html row.link ? icons.plug : icons.shield}
          <span>{row.text}{#if row.link}{" "}<button type="button" class="link" data-link={row.link.url}>{row.link.label}</button>{/if}</span>
        </div>
      {:else if row.kind === "resume"}
        <div class="resume">{@html icons.warn}<span>{row.text}</span>{#if !block.running}<button class="btn-quiet solo" data-act="continue">Continue</button>{/if}</div>
      {:else if row.kind === "memory"}
        <div class="memory-row" class:is-undone={row.undone}>{@html icons.note}<span class="t">{row.text}</span>
          {#if row.undone}<span class="undone">Undone</span>{:else}<button class="link" data-mem-undo={row.memoryId}>Undo</button>{/if}
        </div>
      {:else if row.kind === "error"}
        <div class="msg-error">{@html icons.warn}<div class="body">{row.text}{#if row.link}<br><button class="link" data-link={row.link.url}>{row.link.label}</button>{/if}</div></div>
      {/if}
    {:else if block.kind === "paused"}
      <div class="ask paused">
        <div class="ask-head"><span class="ico">{@html icons.pause}</span>
          <div><h3>{block.paused.long ? "Paused. Continue when you're done." : "Paused while you use this tab"}</h3><p>The agent goes on from the page as you leave it.</p></div>
        </div>
        <div class="actions">
          <button class="btn-primary solo" data-act="resume">{block.paused.by === "takeover" ? "Hand back" : "Continue"}</button>
          {#if block.background}<button type="button" class="btn-quiet solo" data-act="backgroundTask">Continue in background</button>{/if}
          <button class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button>
        </div>
      </div>
    {:else if block.kind === "proposal"}
      {@const status = block.row.state || "open"}
      <div class={"proposal " + status} data-prow={block.row.id}>
        <div class="ask-head"><span class="ico">{@html icons.clock}</span>
          <div><h3>New routine — “{block.row.text}”</h3><p>{block.draft.when || ""} · {block.draft.report === "every" ? "Report every run" : "Report only when something's new"}</p></div>
        </div>
        <p class="context">{block.draft.prompt || ""}</p>
        {#if status === "open"}
          <div class="actions">
            <button type="button" class="btn-primary solo" data-prop="create">Create</button>
            <button type="button" class="btn-quiet solo" data-prop="change">Change</button>
            <button type="button" class="btn-quiet solo" data-prop="cancel">Cancel</button>
          </div>
        {:else if status === "created"}
          <p class="pstate">Created. <button type="button" class="link" data-act="openRoutines">Routines</button></p>
        {:else}<p class="pstate">Cancelled</p>{/if}
      </div>
    {/if}
  {/each}
</div>
