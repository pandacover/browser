<script>
  import { flushSync } from "svelte";
  import AgentSheet from "./AgentSheet.svelte";

  let { closeIcon, dismiss } = $props();
  let sheet;
  let model = $state.raw();
  let prompts = $state.raw([]);
  let name = $state("");
  let text = $state("");
  let pasted = $state("");

  export function render(next, saved, fresh) {
    flushSync(() => {
      if (fresh && next?.kind === "form") {
        name = next.name;
        text = next.text;
      }
      if (!next?.paste) pasted = "";
      model = next ? { ...next } : null;
      prompts = saved;
    });
    sheet.show(!!next);
    if (fresh && next?.kind === "form") document.querySelector(`#pform [name="${next.focus === "text" ? "text" : "name"}"]`)?.focus();
    else if (fresh && next?.paste) document.querySelector('#sheet textarea[name="paste"]')?.focus();
  }
</script>

<AgentSheet id="sheet" title="Saved prompts" bind:this={sheet} {dismiss}>
  {#if model?.kind === "form"}
    <form id="pform" class="pform">
      <h3>{model.id ? "Edit prompt" : "Save as prompt"}</h3>
      <label>Name<input name="name" maxlength="60" spellcheck="false" autocomplete="off" bind:value={name}></label>
      <label>Text<textarea name="text" rows="6" bind:value={text}></textarea></label>
      <p class="fine">Write <b>{"{something}"}</b> for a blank to fill in each time. Tab moves to the next one.</p>
      <div class="actions">
        <button type="button" class="btn-quiet solo" data-pact="cancel">Cancel</button>
        <button type="submit" class="btn-primary solo">Save</button>
      </div>
    </form>
  {:else if model}
    <div class="pman">
      <header><h3>Saved prompts</h3><button type="button" class="tb" data-pact="close" aria-label="Close">{@html closeIcon || ""}</button></header>
      <div class="plist">
        {#each prompts as prompt (prompt.id)}
          <div class="prow" data-id={prompt.id}>
            <div class="pt"><b>{prompt.name}</b><span>{String(prompt.text).split("\n")[0]}</span></div>
            <div class="pacts">
              <button type="button" data-pact="rename">Rename</button><button type="button" data-pact="edit">Edit</button>
              <button type="button" data-pact="copy">Copy as text</button><button type="button" data-pact="delete">Delete</button>
            </div>
          </div>
        {:else}
          <p class="pempty">No saved prompts yet. Hover a message you sent and choose Save as prompt, or type / and pick New prompt.</p>
        {/each}
      </div>
      <div class="ppaste">
        {#if model.paste}
          <textarea name="paste" rows="4" placeholder={"/prompt Name\nWhat to do…"} aria-label="Paste prompt" spellcheck="false" bind:value={pasted}></textarea>
          <div class="perr" role="alert">{model.error}</div>
          <div class="actions">
            <button type="button" class="btn-quiet solo" data-pact="unpaste">Cancel</button>
            <button type="button" class="btn-primary solo" data-pact="import">Add</button>
          </div>
        {:else}
          <button type="button" class="btn-quiet solo" data-pact="paste">Paste prompt</button>
        {/if}
      </div>
    </div>
  {/if}
</AgentSheet>
