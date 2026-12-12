<script>
  import Plus from "@lucide/svelte/icons/plus";
  let { notes, edit, error } = $props();
  const focus = (field) => { field.focus(); };
</script>

{#if edit}
  <div class="notes-head"><h1>{edit.name ? "Edit note" : "New note"}</h1></div>
  <p class="lead">A header (name, title, match: the addresses it's for), then short lines of advice. At most 4,000 characters.</p>
  <textarea class="note-text" spellcheck="false" aria-label="Note" use:focus value={edit.text}
    oninput={(event) => { edit.text = event.currentTarget.value; }}></textarea>
  {#if error}<div class="setup-error error" role="alert">{error}</div>{/if}
  <div class="actions">
    <button type="button" class="btn-primary" data-note-save="1">Save</button>
    <button type="button" class="btn-quiet" data-note-cancel="1">Cancel</button>
  </div>
{:else}
  <div class="notes-head"><h1>Site notes</h1><button type="button" class="btn-quiet solo" data-act="closeNotes">Done</button></div>
  <p class="lead">Advice for a site, given to the agent the first time it works there in a chat.</p>
  <div class="note-list">
    {#each notes.list as note (note.name)}
      {@const kind = note.builtIn ? "Built in" : note.copy ? "Your copy of a built-in" : "Yours"}
      <div class="note">
        <div class="t"><b>{note.title}</b><span>{kind}{note.learned ? " · learned" : ""} · {note.on ? "On" : "Off"}</span></div>
        <div class="note-actions">
          <button type="button" class="link" data-note-edit={note.name}>Edit</button>
          <button type="button" class="link" data-note-off={note.name}>{note.on ? "Turn off" : "Turn on"}</button>
          {#if !note.builtIn}<button type="button" class="link" data-note-delete={note.name}>{note.copy ? "Reset" : "Delete"}</button>{/if}
        </div>
      </div>
    {/each}
  </div>
  {#if notes.errors?.length}<ul class="errors">{#each notes.errors as item}<li>{item.file}: {item.error}</li>{/each}</ul>{/if}
  <div class="back-row"><button type="button" class="btn-quiet solo" data-note-new="1"><Plus />New note</button></div>
{/if}
