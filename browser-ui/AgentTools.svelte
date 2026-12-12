<script>
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  let { mcp, screen } = $props();

  const STATUS = {
    idle: "Not connected yet",
    connecting: "Connecting…",
    signin: "Needs sign-in",
    signingIn: "Signing in…",
    off: "Off",
  };

  function serverStatus(v) {
    if (v.kind === "google") {
      const g = v.google || {};
      if (!g.connected) return v.status === "signingIn" ? "Signing in…" : "Gmail and Calendar · Not connected";
      if (v.status === "ready" || v.status === "off") {
        const who = `Connected as ${g.account || "your account"} · ${(g.granted || []).join(", ")}`;
        return v.status === "off" ? `${who} · Off` : who;
      }
    }
    if (v.status === "ready") return `Connected · ${v.toolCount} ${v.toolCount === 1 ? "tool" : "tools"}`;
    if (v.status === "failed") return `Failed: ${v.error}`;
    return STATUS[v.status] || "";
  }
</script>

<h4>Servers</h4>
<div id="mcp-list" class="site-list">
  {#each mcp?.servers || [] as server (server.id)}
    {@const google = server.kind === "google" ? server.google || {} : null}
    {@const offline = google && !google.connected}
    <div class="mcp-server" class:google={!!google} data-server={server.id}>
      <div class="site-row mcp-row">
        <span class={"mcp-dot " + (offline ? "idle" : server.status)}></span>
        <span class="mcp-text"><span class="site-name">{server.name}</span><small class="mcp-status">{serverStatus(server)}</small></span>
        {#if google && (offline || server.status === "signin") && server.status !== "signingIn"}
          <button type="button" class="btn-quiet solo small" data-google-connect>Connect</button>
        {:else if server.status === "signin" && !google}
          <button type="button" class="btn-quiet solo small" data-mcp-signin={server.id}>Sign in</button>
        {/if}
        {#if !offline}
          <label class="mcp-on" title={server.enabled ? "Turn off" : "Turn on"}>
            <input type="checkbox" data-mcp-on checked={server.enabled} aria-label={"Use " + server.name}>
          </label>
        {/if}
        <button type="button" class="remove" data-mcp-more={server.id} aria-label={"More for " + server.name} title="More"><Ellipsis /></button>
      </div>
      {#if screen.openServer === server.id}
        <div class="mcp-tools">
          {#each server.tools as tool (tool.name)}
            <label class="switch">
              <input type="checkbox" data-mcp-tool={tool.name} checked={tool.on}><span>{tool.title}</span>
              {#if tool.readOnly}<small>reads only</small>{:else if tool.destructive}<small class="warn">can delete</small>{/if}
            </label>
          {:else}<p class="sites-empty">No tools listed yet.</p>{/each}
          <label class="switch ask-every"><input type="checkbox" data-mcp-every checked={server.askEveryTime}><span>Ask before every tool</span></label>
        </div>
      {/if}
    </div>
  {:else}<p class="sites-empty">No servers yet. Add one to give the agent its tools.</p>{/each}
</div>
{#if mcp?.changed}
  <div class="notice mcp-changed">New tools apply to your next chat. <button type="button" class="link" data-act="newChat">New chat</button></div>
{/if}
<form id="google-setup" class="mcp-form google-setup" autocomplete="off" hidden={!screen.googleSetup}>
  <p class="setup-intro">Gmail and Calendar connect through your own Google Cloud project, so your mail goes only between this computer and Google.</p>
  <ol>
    <li>In Google Cloud, make a project and turn on the <button type="button" class="link" data-link="https://console.cloud.google.com/apis/library/gmail.googleapis.com">Gmail API</button> and the <button type="button" class="link" data-link="https://console.cloud.google.com/apis/library/calendar-json.googleapis.com">Google Calendar API</button>.</li>
    <li>On <button type="button" class="link" data-link="https://console.cloud.google.com/auth/audience">Audience</button>, publish the app (In production). On <button type="button" class="link" data-link="https://console.cloud.google.com/auth/clients">Clients</button>, create a client of type Desktop app.</li>
    <li>Copy its client ID and client secret here.</li>
  </ol>
  <input name="clientId" placeholder="Client ID (….apps.googleusercontent.com)" spellcheck="false" aria-label="Client ID">
  <input name="clientSecret" type="password" placeholder="Client secret" aria-label="Client secret">
  <p class="mcp-warn">Google will say the app isn't verified: it's your own app, so continue.</p>
  <button class="btn-primary solo">Connect</button>
</form>
<h4>Add a server</h4>
<div class="mcp-kinds">
  <button type="button" class="btn-quiet solo" class:on={screen.addKind === "remote"} data-add-kind="remote">Remote server</button>
  <button type="button" class="btn-quiet solo" class:on={screen.addKind === "local"} data-add-kind="local">Local command</button>
</div>
<form id="mcp-remote" class="mcp-form" autocomplete="off" hidden={screen.addKind !== "remote"}>
  <input name="url" placeholder="https://example.com/mcp" spellcheck="false" aria-label="Server address">
  <input name="name" placeholder="Name (optional)" spellcheck="false" aria-label="Name">
  <input name="token" type="password" placeholder="Token (optional)" aria-label="Token">
  <button class="btn-primary solo">Connect</button>
</form>
<form id="mcp-local" class="mcp-form" autocomplete="off" hidden={screen.addKind !== "local"}>
  <input name="command" placeholder="Command, like npx" spellcheck="false" aria-label="Command">
  <input name="args" placeholder="Arguments" spellcheck="false" aria-label="Arguments">
  <textarea name="env" rows="2" placeholder="Environment values, one NAME=value per line" spellcheck="false" aria-label="Environment values"></textarea>
  <input name="name" placeholder="Name (optional)" spellcheck="false" aria-label="Name">
  <p class="mcp-warn">This program runs on your computer with your permissions. Only add commands you trust.</p>
  <button class="btn-primary solo">Add</button>
</form>
{#if mcp?.error}<div class="setup-error site-error" role="alert">{mcp.error}</div>{/if}
<p class="sites-note">Tools that only read run on their own. Anything else asks first, once per chat; tools a server says can delete ask every time.</p>
<div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeTools">Back to the chat</button></div>
