<script>
  import { Collapsible, Switch } from "bits-ui";
  import { SvelteSet } from "svelte/reactivity";

  let { icons, send } = $props();
  let model = $state.raw();
  const open = new SvelteSet();

  export function render(next) { model = next; }

  function editValue(input, value) {
    function update(next) {
      const draft = document.activeElement === input ? input.value : next;
      input.defaultValue = next;
      if (input.value !== draft) input.value = draft;
    }
    update(value);
    return { update };
  }

  function disclose(host, expanded) {
    if (expanded) open.add(host);
    else open.delete(host);
  }
</script>

{#snippet note(file, entry)}
  <div class="mem-line">
    <input class="mem-text" data-file={file} data-index={entry.index} use:editValue={entry.text}
      maxlength="200" spellcheck="true" aria-label="Note">
    <button type="button" class="mem-del" data-mem-del={file} data-index={entry.index} title="Delete"
      aria-label={`Delete “${entry.text}”`}>{@html icons.x}</button>
  </div>
{/snippet}

<div id="memory" class="setup memory" hidden>
  {#if model}
    {@const empty = !model.about.length && !model.sites.length}
    <h1>Memory</h1>
    <p class="lead">{empty
      ? "Nothing remembered yet. Tell the agent about yourself, or say “remember that …”, and it shows up here."
      : "Short notes the agent keeps from your chats. Change or delete any of them."}</p>
    {#if !empty}
      <h4>About you</h4>
      <div class="mem-group">
        {#each model.about as entry (entry.index)}{@render note("user", entry)}{:else}<p class="mem-empty">Nothing yet.</p>{/each}
      </div>
    {/if}
    {#if model.sites.length}
      <h4>Sites</h4>
      <div class="mem-group">
        {#each model.sites as site (site.host)}
          <Collapsible.Root class={"mem-site" + (open.has(site.host) ? " open" : "")} open={open.has(site.host)}
            onOpenChange={(expanded) => disclose(site.host, expanded)}>
            <Collapsible.Trigger class="mem-site-head" data-site={site.host}>{@html open.has(site.host) ? icons.chev : icons.right}<span>{site.host} — {site.notes.length} {site.notes.length === 1 ? "note" : "notes"}</span></Collapsible.Trigger>
            <Collapsible.Content>
              {#if open.has(site.host)}
                {#each site.notes as entry (entry.index)}{@render note(site.file, entry)}{/each}
              {/if}
            </Collapsible.Content>
          </Collapsible.Root>
        {/each}
      </div>
    {/if}
    <div class="mem-foot">
      <Switch.Root class="mem-switch" bind:checked={() => !!model.enabled, (on) => send("memorySetEnabled", { on })}>
        <span class="track"><Switch.Thumb class="knob" /></span><span>Remember things from chats</span>
      </Switch.Root>
      {#if !model.enabled}
        <div class="fine">{@html icons.shield}<span>Off: the agent doesn't read or add notes. “Remember that …” still works, and what's here stays until you forget it.</span></div>
      {/if}
      {#if !empty}<button type="button" class="btn-quiet solo danger" data-act="forgetAll">Forget everything</button>{/if}
    </div>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="memoryClose">Back to the chat</button></div>
  {/if}
</div>
