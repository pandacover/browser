<script>
  import X from "@lucide/svelte/icons/x";
  let { vault } = $props();

  const POLICIES = [["ask", "Ask every time"], ["task", "Ask once per task"], ["always", "Always"], ["never", "Never"]];
  const CARD_POLICIES = [["ask", "Ask every time"], ["never", "Never"]];

  /** One line of the activity log. */
  function activityText(l) {
    const as = l.account ? ` as ${l.account}` : "";
    const card = l.account || "a card";
    const lines = {
      filled: { "sign-in": `Signed in to ${l.site}${as}`, code: `Filled a code on ${l.site}${as}`, card: `Filled ${card} on ${l.site}` },
      refused: { "sign-in": `Didn't sign in to ${l.site}`, code: `Didn't fill a code on ${l.site}`, card: `Didn't fill a card on ${l.site}` },
      declined: { "sign-in": `You said no to signing in to ${l.site}${as}`, code: `You said no to a code on ${l.site}${as}`, card: `You said no to filling ${card} on ${l.site}` },
    };
    const what = (lines[l.outcome] && lines[l.outcome][l.what]) || `${l.what} on ${l.site}: ${l.outcome}`;
    return [l.when, what + (l.why ? `: ${l.why}` : ""), l.task].filter(Boolean).join(" · ");
  }
</script>

<p class="sites-note vault-intro">The agent can sign in with these without seeing them; each use follows its setting, and a card asks every time. They're kept in this computer's credential store.</p>
<h4>Saved</h4>
<div id="vault-list" class="site-list">
  {#each vault.entries || [] as entry (entry.id)}
    {@const card = entry.kind === "card"}
    {@const name = card ? entry.username : entry.site}
    {@const sub = card ? ["Card", entry.used] : [entry.username, entry.totp && "6-digit codes", entry.used]}
    {@const waiting = vault.verifying === entry.id}
    <div class="vault-row" data-entry={entry.id}>
      <div class="vault-who">
        <span class="site-name">{name}</span><small class="vault-sub">{sub.filter(Boolean).join(" · ")}</small>
        {#if entry.lapsed}<small class="lapsed">Not used for 30 days, so it asks again.</small>{/if}
        {#if waiting}<small class="verifying">Confirm it's you with {vault.verifier}…</small>{/if}
      </div>
      <select data-vault-policy aria-label={"When the agent may use " + name} disabled={waiting}>
        {#each card ? CARD_POLICIES : POLICIES as [value,label]}<option {value} selected={entry.policy === value}>{label}</option>{/each}
      </select>
      <button type="button" class="remove" data-vault-remove={entry.id} aria-label={"Remove " + name} title="Remove"><X /></button>
    </div>
  {:else}<p class="sites-empty vault-empty">Nothing saved yet. Add a sign-in, or import the passwords file Edge or Chrome exports.</p>{/each}
</div>
<div id="vault-msg">
  {#if vault.error}<div class="setup-error" role="alert">{vault.error}</div>
  {:else if vault.notice}<div class="notice vault-notice" role="status">{vault.notice}</div>{/if}
</div>
<h4>Add a sign-in</h4>
<form id="vault-add" class="vault-form" autocomplete="off">
  <input name="site" placeholder="github.com" spellcheck="false" aria-label="Site">
  <input name="username" placeholder="Username or email" spellcheck="false" aria-label="Username">
  <input name="password" type="password" placeholder="Password" aria-label="Password" autocomplete="new-password">
  <input name="totp" placeholder="Authenticator setup key (optional)" spellcheck="false" aria-label="Authenticator setup key, for 6-digit codes" title="The key a site shows when you set up an authenticator app. The agent can then fill its 6-digit codes.">
  <button type="submit" class="btn-quiet solo">Save</button>
</form>
<h4>Add a card</h4>
<form id="vault-card" class="vault-form" autocomplete="off">
  <input name="number" inputmode="numeric" placeholder="Card number" aria-label="Card number">
  <div class="vault-pair"><input name="expiry" placeholder="MM/YY" aria-label="Expiry"><input name="cvc" type="password" inputmode="numeric" placeholder="Security code" aria-label="Security code" autocomplete="off"></div>
  <input name="name" placeholder="Name on card" aria-label="Name on card">
  <button type="submit" class="btn-quiet solo">Save card</button>
</form>
<div class="vault-tools">
  <label class="btn-quiet solo vault-import">Import passwords file…<input id="vault-import" type="file" accept=".csv,text/csv" hidden></label>
  <button type="button" class="btn-quiet solo" data-act="vaultActivity">{vault.activity ? "Hide activity" : "Activity"}</button>
</div>
<div id="vault-log-box">
  {#if vault.activity?.length}
    <ul class="vault-log">{#each vault.activity as item}<li>{activityText(item)}</li>{/each}</ul>
  {:else if vault.activity}
    <p class="vault-log empty">Nothing yet. Every fill, refusal and no is kept for 30 days.</p>
  {/if}
</div>
<div class="back-row"><button type="button" class="btn-quiet solo" data-act="vaultClose">Back to the chat</button></div>
