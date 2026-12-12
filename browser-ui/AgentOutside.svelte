<script>
  import Plug from "@lucide/svelte/icons/plug";
  import X from "@lucide/svelte/icons/x";
  let { outside, open } = $props();
  const setups = [["claude", "Claude Code", "Run this in a terminal:"], ["codex", "Codex", "Add this to ~/.codex/config.toml:"], ["cursor", "Cursor", "Add this to ~/.cursor/mcp.json:"]];
  function ago(t) {
    const secs = Math.max(0, Math.floor(Date.now() / 1000) - t);
    if (secs < 60) return "just now";
    if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
    if (secs < 86400) return `${Math.floor(secs / 3600)} h ago`;
    return `${Math.floor(secs / 86400)} d ago`;
  }
</script>

<!-- Only an explicit click answers these. Enter and Esc belong to the task. -->
<div id="outside-asks" class="outside-asks" hidden={!outside?.asks?.length}>
  {#each outside?.asks || [] as request (request.id)}
    <div class="ask outside-ask" role="alertdialog" aria-label={request.name + " wants to use your browser"} data-conn={request.id}>
      <div class="ask-head"><span class="ico"><Plug /></span><div><h3>{request.name} wants to use your browser</h3><p>It will see your open tabs and can read pages, and click and type with your approval, like the agent.</p></div></div>
      <p class="unverified" title="Any program can give itself a name">Unverified name · {request.path || request.exe || "unknown program"}</p>
      <div class="actions">
        <button class="btn-primary solo" data-outside-answer="allow">Allow</button>
        <button class="btn-quiet solo" data-outside-answer="once">Allow once</button>
        <button class="btn-quiet solo" data-outside-answer="deny">Don't allow</button>
      </div>
    </div>
  {/each}
</div>
<div id="outside" class="sites outside" hidden={!open}>
  {#if open}
    <label class="switch outside-switch"><input type="checkbox" id="outside-on" checked={!!outside?.on}><span>Let other apps use the browser</span></label>
    <p id="outside-note" class="sites-note outside-note">
      {#if !outside?.on}Off. Apps on this computer can't use your browser.
      {:else if outside.listening === false}Another window of this browser is taking apps' requests. Close it, then open this one again.
      {:else}Apps on this computer can ask to use your browser. You approve each app once, and you see everything they do.{/if}
    </p>
    <div id="outside-apps-box" hidden={!outside?.on}>
      <h4>Connected apps</h4>
      <div id="outside-apps" class="site-list">
        {#each outside?.apps || [] as app (app.id)}
          <div class="site-row outside-app" data-app={app.id}>
            <span class="outside-who"><span class="site-name">{app.name}</span><small>{!app.allowed ? "Not allowed" : app.connected ? "Using the browser now" : "Last used " + ago(app.lastUsed)}{app.exe ? " · " + app.exe : ""}</small></span>
            <button type="button" class="remove" data-outside-remove={app.id} aria-label={"Remove " + app.name} title="Remove: it asks again next time"><X /></button>
          </div>
        {:else}<p class="sites-empty">No apps yet. An app asks here the first time it wants to use the browser.</p>{/each}
      </div>
    </div>
    <h4>Set up an app</h4>
    <div id="outside-setups">
      {#each setups as [key,name,how]}
        <div class="outside-setup" data-setup={key}>
          <div class="outside-setup-head"><b>{name}</b><button type="button" class="btn-quiet solo" data-copy-setup={key}>Copy</button></div>
          <span>{how}</span><pre>{outside?.setup?.[key] || ""}</pre>
        </div>
      {/each}
    </div>
    <p class="sites-note">Every question still comes here, and Stop or Esc stops what an app is doing. What an app reads is sent to that app and whatever service it uses.</p>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeOutside">Back to the chat</button></div>
  {/if}
</div>
