<script>
  import { prewarmSearch } from "./prewarm.js";
  import ControlHint from "./ControlHint.svelte";
  import { attachComposer } from "./composer-view.js";
  import { RadioGroup } from "bits-ui";
  import Globe from "@lucide/svelte/icons/globe";
  import { flushSync, onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { connectSurface, post } from "./bridge";

  let text;
  let form;
  let composer;
  let mode = $state("ask");
  let canSend = $state(false);
  let tiles = $state.raw([]);
  const badIcons = new SvelteSet();
  let chosen = false;
  let prewarm = false;

  function looksLikeAddress(value) {
    return addressIntent(value)?.isSearch === false;
  }

  function setMode(next) {
    chosen = true;
    mode = next;
    maybePrewarm();
  }

  function choose(next) {
    setMode(next);
    text.focus();
  }

  function maybePrewarm() {
    if (prewarm && mode === "go" && /\S\s+\S/.test(text.value) && !looksLikeAddress(text.value)) prewarmSearch();
  }

  function refresh() {
    if (!chosen) mode = looksLikeAddress(text.value) && !composer.hasMentions() ? "go" : "ask";
    canSend = !!text.value.trim();
    text.style.height = "auto";
    text.style.height = `${text.scrollHeight}px`;
    composer.paint();
    maybePrewarm();
  }

  function submit() {
    const value = text.value.trim();
    if (!value) return;
    if (mode === "go") {
      // Send an explicit web URL so the native fallback doesn't reinterpret
      // bracketed IPs or international domain names as search terms.
      const { isSearch, url } = addressIntent(value);
      return post({ cmd: "go", text: !isSearch && /^https?:\/\//i.test(url) ? url : value });
    }
    const { mentions } = composer.value();
    post(mentions.length ? { cmd: "ask", text: value, mentions } : { cmd: "ask", text: value });
  }

  function onSubmit(event) {
    event.preventDefault();
    submit();
  }

  function onKey(event) {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      submit();
    } else if (event.key === "Tab" && !event.shiftKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      setMode(mode === "ask" ? "go" : "ask");
    }
  }

  function shortTitle(tile) {
    let title = (tile.title || "").split(/\s+[·|–—-]\s+/)[0].trim();
    if (!title) {
      try { title = new URL(tile.url).host.replace(/^www\./, ""); }
      catch { title = tile.url; }
    }
    return title.length > 28 ? `${title.slice(0, 27).trimEnd()}…` : title;
  }

  onMount(() => {
    composer = attachComposer(text, {
      post: (cmd, extra) => post({ cmd, ...extra }),
      placement: "below",
      anchor: form,
      onChange: refresh,
    });
    const disconnect = connectSurface((message) => {
      if (message.type === "ntp") {
        prewarm = !!message.prewarm;
        const supplied = Array.isArray(message.tiles) ? message.tiles : [];
        flushSync(() => { tiles = supplied.filter((tile) => tile?.url).slice(0, 6); });
      } else if (message.type === "prewarm") prewarm = !!message.enabled;
      else if (message.type === "composerItems") composer.receive(message);
    });
    refresh();
    text.focus();
    return disconnect;
  });
</script>

<main>
  <h1>Where to next?</h1>
  <form id="ask-box" autocomplete="off" bind:this={form} onsubmit={onSubmit}>
    <textarea id="text" rows="2" spellcheck="false" placeholder="Ask the agent, or go to a site" aria-label="Ask the agent, or go to a site" bind:this={text} oninput={refresh} onkeydown={onKey}></textarea>
    <div class="row">
      <span class="grow"></span>
      <RadioGroup.Root class="seg" value={mode} onValueChange={setMode} aria-label="Ask the agent or go to a site">
        <RadioGroup.Item id="mode-ask" value="ask" onclick={() => choose("ask")} title="Ask the agent (Tab to switch)">
          <svg viewBox="0 0 16 16"><path d="M2.75 4.75a2 2 0 0 1 2-2h6.5a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2H7.5L4.5 13.5v-2.25a2 2 0 0 1-1.75-2z"/><path d="M5.75 7h.01M8 7h.01M10.25 7h.01" stroke-width="1.9"/></svg>Ask
        </RadioGroup.Item>
        <RadioGroup.Item id="mode-go" value="go" onclick={() => choose("go")} title="Go to a site or search (Tab to switch)">
          <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M2 8h12M8 2c-2.1 2.4-2.1 9.6 0 12M8 2c2.1 2.4 2.1 9.6 0 12"/></svg>Go
        </RadioGroup.Item>
      </RadioGroup.Root>
      <button type="submit" id="send" aria-label="Send" disabled={!canSend}>
        <svg viewBox="0 0 16 16"><path d="M8 12.75V3.5M4.25 7.25L8 3.5l3.75 3.75"/></svg>
      </button>
    </div>
  </form>
  <div id="chips">
    {#each tiles as tile}
      <button type="button" class="chip" title={tile.url} onclick={() => post({ cmd: "go", text: tile.url })}>
        {#if tile.favicon && !badIcons.has(tile.favicon)}
          <img alt="" src={tile.favicon} onerror={() => badIcons.add(tile.favicon)}>
        {:else}
          <Globe size={14} />
        {/if}
        <span>{shortTitle(tile)}</span>
      </button>
    {/each}
  </div>
</main>

<ControlHint />
