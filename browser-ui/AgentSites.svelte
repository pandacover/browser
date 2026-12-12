<script>
  import X from "@lucide/svelte/icons/x";
  let { state } = $props();
  const levels = [["act", "Can act"], ["read", "Read only"], ["blocked", "No access"]];
  const switches = [["history", "Search my history and archive"], ["navigate", "Open sites I didn't name"], ["act", "Click and type on pages"]];
</script>

{#snippet options(level)}
  {#each levels as [value, label]}<option {value} selected={level === value}>{label}</option>{/each}
{/snippet}

<h4>Sites</h4>
<div id="site-list" class="site-list">
  {#each state.sites || [] as row (row.site)}
    <div class="site-row" data-site={row.site}>
      <span class="site-name">{row.site}</span>
      <select aria-label={"Level for " + row.site}>{@render options(row.level)}</select>
      <button type="button" class="remove" data-remove={row.site} aria-label={"Remove " + row.site} title="Remove: ask again"><X /></button>
    </div>
  {:else}
    <p class="sites-empty">No sites yet. The agent asks the first time it wants to click or type on one.</p>
  {/each}
</div>
<form id="site-form" class="site-add" autocomplete="off">
  <input id="site-input" name="site" placeholder="example.com" spellcheck="false" aria-label="Add a site">
  <select id="site-level" aria-label="Its level">{@render options("blocked")}</select>
  <button id="site-add" class="btn-quiet solo">Add</button>
</form>
{#if state.siteError}<div class="setup-error site-error" role="alert">{state.siteError}</div>{/if}
<h4>The agent may</h4>
<div class="switches">
  {#each switches as [name, label]}
    <label class="switch"><input type="checkbox" {name} checked={!!state.switches?.[name]}><span>{label}</span></label>
  {/each}
</div>
<p class="sites-note">Sites not listed: the agent asks before clicking or typing, and can read them.</p>
<div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeSites">Back to the chat</button></div>
