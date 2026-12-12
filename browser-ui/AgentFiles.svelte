<script>
  import File from "@lucide/svelte/icons/file";
  import Folder from "@lucide/svelte/icons/folder";
  import Plus from "@lucide/svelte/icons/plus";
  let { folders, files, open, showOutputs } = $props();
</script>

<div id="folders" class="setup folders" hidden={!open}>
  {#if open}
    <h1>Files the agent can use</h1>
    <p class="lead">The agent can read the files in these folders and attach them to forms on pages, asking you first for each site. It never changes or deletes them.</p>
    {#if folders?.length}
      <div class="folder-list">
        {#each folders as folder (folder.path)}
          <div class="folder">
            <span class="fico"><Folder /></span>
            <span class="ft"><b>{folder.name}</b><small>{folder.path}</small></span>
            <button type="button" class="btn-quiet solo" data-remove-folder={folder.path}>Remove</button>
          </div>
        {/each}
      </div>
    {:else}<div class="folder-empty">No folders yet. The agent can't read or upload your files until you share a folder.</div>{/if}
    <div class="folder-actions"><button type="button" class="btn-primary solo" data-act="addFolder"><Plus />Add a folder…</button></div>
    <div class="fine"><File /><span>What the agent saves (tables, notes) goes to Downloads/Agent, and its downloads to Downloads. It can use those too.</span></div>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeFolders">Back to the chat</button></div>
  {/if}
</div>
<div id="outputs" class="outputs" aria-label="Files from this chat" hidden={!showOutputs || !files?.length}>
  {#if files?.length}
    <span class="count"><File />{files.length} {files.length === 1 ? "file" : "files"}</span>
    {#each files as file (file.id)}
      <span class="sep">·</span><button type="button" class="out" data-file={file.id} title={file.path}>{file.name}</button>
    {/each}
  {/if}
</div>
