<script>
  import { Collapsible } from "bits-ui";
  import { flushSync } from "svelte";
  import ProviderLogo from "./ProviderLogo.svelte";

  let { icons, mac, choose } = $props();
  let setup = $state.raw({});
  let current = $state("");
  let hints = $derived(setup.hints || {});
  const providers = [
    { id: "anthropic", label: "Use my Anthropic key", detail: "Claude · pay Anthropic per use", placeholder: "sk-ant-…",
      site: "console.anthropic.com", url: "https://console.anthropic.com/settings/keys" },
    { id: "openai", label: "Use my OpenAI key", detail: "GPT · pay OpenAI per use", placeholder: "sk-…",
      site: "platform.openai.com", url: "https://platform.openai.com/api-keys" },
  ];

  export function render(value, next) {
    const changed = current !== next;
    flushSync(() => { setup = value; current = next; });
    if (changed && current) document.querySelector('#setup input[name="key"]')?.focus();
  }
</script>

<div id="setup" class="setup" hidden>
  <h1>Choose what runs the agent</h1>
  <p class="lead">The agent reads and acts in your tabs. It runs on the account you pick here, and you can change it any time.</p>
  <div class="options">
    {#each providers as provider (provider.id)}
      <Collapsible.Root open={current === provider.id} onOpenChange={(open) => choose(open ? provider.id : "")}>
        {#snippet child({ props })}
          <div {...props} class="provider-option">
            <Collapsible.Trigger data-choice={provider.id} class={"option" + (current === provider.id ? " open" : "")}>
              <span class="provider-icon"><ProviderLogo provider={provider.id} /></span>
              <span class="t"><b>{provider.label}</b><span>{hints[provider.id] ? `Key ${hints[provider.id]} saved` : provider.detail}</span></span>
              <span class="provider-chevron">{@html icons.right || ""}</span>
            </Collapsible.Trigger>
            <Collapsible.Content>
              <form class="keyform" data-key={provider.id}>
                <div class="keyfield">
                  <input name="key" type="password" placeholder={provider.placeholder} spellcheck="false"
                    autocomplete="off" aria-label="API key">
                  <button type="submit" class="btn-primary solo">Connect</button>
                </div>
                {#if hints[provider.id]}
                  <div class="fine">{@html icons.key}<span>Saved key {hints[provider.id]}.
                    <button type="button" class="link" data-use={provider.id}>Use it</button> ·
                    <button type="button" class="link" data-forget={provider.id}>Remove it</button></span></div>
                {/if}
                <div class="fine">{@html icons.shield}<span>Saved in {mac ? "your Keychain" : "Windows Credential Manager"}. Web pages and this panel never see it again.</span></div>
                <div class="fine">{@html icons.open}<span>No key yet? <button type="button" class="link" data-link={provider.url}>Create one at {provider.site}</button></span></div>
              </form>
            </Collapsible.Content>
          </div>
        {/snippet}
      </Collapsible.Root>
    {/each}
  </div>
  <div class="or">or</div>
  <button type="button" class="chatgpt-btn" data-act={hints.chatgpt && !setup.waiting ? "useChatGPT" : "signIn"}>
    <ProviderLogo provider="openai" />Continue with ChatGPT
  </button>
  {#if setup.waiting}
    <div class="waiting"><span class="spin"></span><span class="grow">Finish signing in on the <b>ChatGPT</b> tab that just opened. The agent can't see that tab.</span><button type="button" class="btn-quiet solo" data-act="cancelSignIn">Cancel</button></div>
  {:else if hints.chatgpt}
    <div class="under">Signed in as {hints.chatgpt}. <button type="button" class="link" data-forget="chatgpt">Sign out</button></div>
  {:else}
    <div class="under">Uses your Plus or Pro plan, no key needed</div>
  {/if}
  {#if setup.error}<div class="setup-error" role="alert">{setup.error}</div>{/if}
  <div class="sent">
    <h4>What the agent sends to the provider you choose</h4>
    <ul>
      <li>{@html icons.eye || ""}<span>The pages you ask about, and your tabs and spaces</span></li>
      <li>{@html icons.history || ""}<span>Your history and bookmarks, when a task needs them</span></li>
      <li class="never">{@html icons.shield || ""}<span>Never your passwords, cookies or card details</span></li>
    </ul>
  </div>
  {#if setup.back}
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeSetup">Back to the chat</button></div>
  {/if}
</div>
