<script>
  import { Collapsible } from "bits-ui";

  let { row, data, markdown, canOpen, fileIcon } = $props();
  let table = $derived(data.kind === "table" && Array.isArray(data.rows));
  let coverage = $derived(Array.isArray(data.evidence) ? data.coverage : "Saved before passage verification was available.");
  let passages = $derived(data.evidence?.length ? data.evidence : []);
  let sources = $derived(passages.length ? passages : data.sources || []);
  let unreachable = $derived(data.unreachable || []);
</script>

{#snippet citation(source, label = source.id ?? source.n)}
  <button type="button" class="cite" data-link={source.url} title={source.quote || source.site}>{label}</button>
{/snippet}

{#snippet entry(item)}
  {#if item.value}<span class="cv">{item.value}</span>{/if}
  {#if (item.evidence || item.sources)?.length}
    <span class="cites">{#each item.evidence || item.sources as source}{@render citation(source)}{/each}</span>
  {/if}
  {#if item.note}<span class="cn">{item.note}</span>{/if}
{/snippet}

<div class="output-card" data-row={row}>
  <div class="oc-head">
    <span class="fico">{@html fileIcon}</span>
    <div class="oc-name"><b class="oc-title">{data.title}</b><small class="oc-line">{data.line}</small></div>
  </div>
  {#if coverage}<p class="oc-coverage">{coverage}</p>{/if}
  {#if table}
    <div class="oc-table">
      <table>
        <thead><tr>{#each data.columns || [] as heading}<th>{heading}</th>{/each}</tr></thead>
        <tbody>{#each data.rows as cells}<tr>{#each cells as cell}<td>{@render entry(cell)}</td>{/each}</tr>{/each}</tbody>
      </table>
    </div>
  {:else if Array.isArray(data.statements)}
    <div class="oc-doc">{#each data.statements as statement}<p>{@render entry(statement)}</p>{/each}</div>
  {:else}
    <div class="oc-doc">{@html markdown}</div>
  {/if}
  {#if sources.length}
    <Collapsible.Root class={"oc-sources" + (passages.length ? " oc-evidence" : "")}>
      <Collapsible.Trigger>{passages.length ? "Captured passages" : "Sources"}</Collapsible.Trigger>
      <Collapsible.Content>
        <ol>
          {#each sources as source}
            <li>{@render citation(source, `${passages.length ? source.id : source.n} ${source.site}`)}{#if passages.length}{` “${source.quote}”`}{/if}</li>
          {/each}
        </ol>
      </Collapsible.Content>
    </Collapsible.Root>
  {/if}
  {#if unreachable.length}
    <div class="oc-unreach">
      <p class="oc-label">Couldn't read:</p>
      <ul>{#each unreachable as source}<li>{source.label}</li>{/each}</ul>
      {#if unreachable.some((source) => source.retry)}
        <p>Sign in where needed and press <button type="button" class="link" data-research-retry={row}>Retry these</button></p>
      {/if}
    </div>
  {/if}
  <div class="oc-actions">
    <button type="button" class="btn-quiet" data-research-open={Number(data.file)} disabled={!canOpen}>Open</button>
    <button type="button" class="btn-quiet" data-research-copy={row}>Copy</button>
    {#if data.kind === "table" && data.csv}<button type="button" class="btn-quiet" data-research-csv={row}>Save as CSV</button>{/if}
  </div>
</div>
