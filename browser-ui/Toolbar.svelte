<script lang="ts">
  import { Progress, Toggle } from "bits-ui";
  import Info from "@lucide/svelte/icons/info";
  import LockKeyhole from "@lucide/svelte/icons/lock-keyhole";
  import Search from "@lucide/svelte/icons/search";
  import { flushSync, onMount } from "svelte";
  import { connectSurface, post } from "./bridge";

  type ToolbarState = {
    type?: "state";
    tab?: { url?: string; canBack?: boolean; canForward?: boolean; loading?: boolean; newTab?: boolean; error?: string } | null;
    bookmarked?: boolean; inactive?: boolean; color?: string; chromeColor?: string; surfaceColor?: string;
    sidebarButton?: boolean; sidebarInset?: number; windowButtons?: boolean; agentButton?: boolean;
    agent?: "off" | "open" | "busy" | "attn"; running?: boolean; placeholder?: boolean;
    maximized?: boolean; split?: boolean; splitMenu?: boolean; pageItem?: { label?: string } | null;
  };
  const mac = /^Mac/.test(navigator.platform);
  const shortcuts: [RegExp, string][] = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
  const keys = (hint: string) => mac ? shortcuts.reduce((text, [from, to]) => text.replace(from, to), hint) : hint;
  const agentTitles = { off: "Open the agent (Ctrl+J)", open: "Close the agent (Ctrl+J)", busy: "The agent is working (Ctrl+J)", attn: "The agent needs you (Ctrl+J)" };
  let model = $state.raw<ToolbarState>({});
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout>;
  let url = $derived(model.tab?.url || "");
  let error = $derived(model.tab?.error || "");
  let canBack = $derived(!!model.tab?.canBack);
  let canForward = $derived(!!model.tab?.canForward);
  let loading = $derived(!!model.tab?.loading && !model.tab.newTab);
  let [host, path] = $derived(url && !error ? splitUrl(url) : ["", ""]);
  let agent = $derived(model.agent ?? "off");
  let label = $derived(model.pageItem?.label || "");
  let secure = $derived(url.startsWith("https:"));
  let insecure = $derived(url.startsWith("http:"));

  function splitUrl(url: string) {
    try {
      const parsed = new URL(url);
      if (parsed.protocol === "https:" || parsed.protocol === "http:") {
        const suffix = parsed.pathname + parsed.search;
        return [parsed.host.replace(/^www\./, ""), suffix === "/" ? "" : suffix];
      }
      if (parsed.protocol === "file:") return [decodeURIComponent(parsed.pathname.split("/").pop() || url), ""];
    } catch {}
    return [url, ""];
  }

  function send(cmd: string, extra = {}) {
    post({ cmd, ...extra });
  }

  async function copy() {
    if (!url) return;
    try { await navigator.clipboard.writeText(url); } catch { return; }
    copied = true;
    clearTimeout(copyTimer);
    copyTimer = setTimeout(() => { copied = false; }, 1200);
  }

  function syncDisabled(button: HTMLButtonElement, disabled: boolean) {
    function update(next: boolean) {
      if (button.disabled !== next) button.disabled = next;
    }
    update(disabled);
    return { update };
  }

  function windowDrag(event: MouseEvent) {
    if (event.button !== 0 || (event.target as Element).closest("button, #omnibox")) return;
    send(event.detail === 2 ? "maximize" : "dragWindow");
  }

  function toggleSplitMenu(event: MouseEvent & { currentTarget: HTMLButtonElement }) {
    const fromRight = Math.round(innerWidth - event.currentTarget.getBoundingClientRect().right);
    send("pickSplitTab", { fromRight, ...(event.detail === 0 ? { keyboard: true } : {}) });
  }

  function reloadUi(event: KeyboardEvent) {
    if (event.key === "F5" && event.ctrlKey && event.shiftKey) {
      event.preventDefault();
      send("reloadUi");
    }
  }

  $effect(() => {
    const classes = {
      inactive: model.inactive, "sidebar-button": model.sidebarButton, placeholder: model.placeholder,
      "window-buttons": model.windowButtons, "agent-button": model.agentButton, running: model.running,
      maximized: model.maximized, mac,
    };
    for (const [name, enabled] of Object.entries(classes)) document.body.classList.toggle(name, !!enabled);
    const root = document.documentElement;
    const colors = { "--space": model.color, "--chrome-background": model.chromeColor, "--space-surface": model.surfaceColor };
    for (const [name, color] of Object.entries(colors)) {
      if (root.style.getPropertyValue(name) !== (color || "")) root.style.setProperty(name, color || "");
    }
    root.toggleAttribute("data-space-theme", !!model.surfaceColor);
  });

  onMount(() => {
    const disconnect = connectSurface((message: ToolbarState) => {
      if (message.type === "state") flushSync(() => { model = message; });
    });
    Object.defineProperty(window, "state", { get: () => model, configurable: true });
    Object.assign(window, { send });
    send("ready");
    return () => { clearTimeout(copyTimer); disconnect(); };
  });
</script>

<svelte:window onkeydown={reloadUi} oncontextmenu={(event) => event.preventDefault()} />

<!-- One per page card, across its top (30 px). Empty space in it moves the window.
     The last card's toolbar also spans the agent panel, so the Agent button never moves. -->
<!-- svelte-ignore a11y_no_static_element_interactions (Empty space is the native drag region.) -->
<header id="toolbar" onmousedown={windowDrag}
  style:--toolbar-start-inset={Number.isFinite(model.sidebarInset) ? model.sidebarInset + "px" : undefined}>
  <div id="toolbar-start" class="toolbar-side">
    <button id="back" class="tb" title={keys("Back (Alt+Left)")} aria-label="Back" use:syncDisabled={!canBack} onclick={() => send("back")}>
      <svg viewBox="0 0 16 16"><path d="M9.75 3.5L5.25 8l4.5 4.5"/></svg>
    </button>
    <button id="forward" class="tb" title={keys("Forward (Alt+Right)")} aria-label="Forward" use:syncDisabled={!canForward} onclick={() => send("forward")}>
      <svg viewBox="0 0 16 16"><path d="M6.25 3.5L10.75 8l-4.5 4.5"/></svg>
    </button>
    <button id="reload" class="tb" class:loading title={loading ? "Stop" : keys("Reload (F5)")}
      aria-label="Reload" hidden={!!error} onclick={() => send(loading ? "stop" : "reload")}>
      <svg class="reload-icon" viewBox="0 0 16 16"><path d="M13.25 8a5.25 5.25 0 1 1-1.54-3.71M12.25 1.75v2.75H9.5"/></svg>
      <svg class="stop-icon" viewBox="0 0 16 16"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>
    </button>
    <button id="retry-page" class="tb word" aria-label="Retry" hidden={!error}
      title={error ? keys(error + ". Retry (F5)") : ""} onclick={() => send("reload")}>
      <svg viewBox="0 0 16 16"><path d="M13.25 8a5.25 5.25 0 1 1-1.54-3.71M12.25 1.75v2.75H9.5"/></svg>
      <span class="word-label">Retry</span>
    </button>
  </div>

  <!-- Shows the current site; clicking it opens the command bar (same as Ctrl+L). -->
  <div id="omnibox">
    <button id="address" title={(url || "Search or enter address") + " (" + keys("Ctrl+L") + ")"} onclick={() => send("openCommandBar")}>
      <span id="site-icon" aria-hidden="true" class:insecure data-icon={secure ? "lock" : insecure ? "infoinsecure" : url ? "info" : "search"}
        title={secure ? "Connection is secure" : insecure ? "Not secure" : ""}>
        {#if secure}<LockKeyhole />{:else if url}<Info />{:else}<Search />{/if}
      </span>
      <span id="address-text" class:empty={!host && !error}><span id="page-error" role="status">{error}</span><span id="address-host">{host}</span><span id="address-path">{path}</span></span>
    </button>
    <button id="copy-link" class="tb" title={copied ? "Copied" : "Copy link"} aria-label="Copy link" tabindex="-1" class:done={copied} disabled={!url} onclick={copy}>
      <svg class="copy-icon" viewBox="0 0 16 16"><path d="M6.75 9.25l2.5-2.5M5.5 7.25L4.25 8.5a2.47 2.47 0 0 0 3.5 3.5L9 10.75M7 5.25L8.25 4a2.47 2.47 0 0 1 3.5 3.5L10.5 8.75"/></svg>
      <svg class="done-icon" viewBox="0 0 16 16"><path d="M3.75 8.25l2.75 2.75 5.75-6"/></svg>
    </button>
  </div>
  <div id="toolbar-end" class="toolbar-side">
    <!-- The page button: only on pages a site skill knows (an email thread: "Handle this email";
         elsewhere on the site just the icon). It opens the agent with the item as context. -->
    <button id="page-item" class={"tb" + (label ? " word" : "")} title="Ask the agent about this page"
      aria-label={label || "Ask the agent about this page"} hidden={!model.pageItem} onclick={() => send("pageItem")}>
      <svg viewBox="0 0 16 16"><path d="M8 1.75l1.3 3.45 3.45 1.3-3.45 1.3L8 11.25 6.7 7.8 3.25 6.5 6.7 5.2z"/><path d="M12.5 10.5l.55 1.45 1.45.55-1.45.55-.55 1.45-.55-1.45-1.45-.55 1.45-.55z"/></svg>
      <span id="page-item-label" class="word-label">{label}</span>
    </button>
    <Toggle.Root id="bookmark" class={"tb" + (model.bookmarked ? " on" : "")} pressed={!!model.bookmarked}
      title={keys(model.bookmarked ? "Remove bookmark (Ctrl+D)" : "Bookmark this page (Ctrl+D)")}
      aria-label="Bookmark" disabled={!url} onPressedChange={() => send("toggleBookmark")}>
      <svg viewBox="0 0 16 16"><path d="M8 2.25l1.7 3.6 3.9.5-2.9 2.7.75 3.9L8 11.05 4.55 12.95l.75-3.9-2.9-2.7 3.9-.5z"/></svg>
    </Toggle.Root>
    <button id="split" class="tb" class:on={!!(model.split || model.splitMenu)} title="Choose where to split"
      aria-label="Split view" aria-haspopup="menu" aria-expanded={!!model.splitMenu}
      onclick={toggleSplitMenu}>
      <svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10"/></svg>
    </button>

    <!-- Only in the last card's toolbar. -->
    <span id="agent-sep" class="sep"></span>
    <Toggle.Root id="agent-button" class="tb" data-agent={agent} title={keys(agentTitles[agent])} aria-label="Agent"
      {...{ "aria-description": agent === "busy" ? "Working" : agent === "attn" ? "Needs you" : "" }}
      pressed={agent === "open"} onPressedChange={() => send("toggleAgent")}>
      <svg viewBox="0 0 16 16"><path d="M2.75 4.75a2 2 0 0 1 2-2h6.5a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2H7.5L4.5 13.5v-2.25a2 2 0 0 1-1.75-2z"/><path d="M5.75 7h.01M8 7h.01M10.25 7h.01" stroke-width="1.9"/></svg>
      <span class="pulse" aria-hidden="true"></span>
    </Toggle.Root>

    <!-- Only in the last card's toolbar (macOS has its own traffic lights instead). -->
    <div id="window-controls">
      <button id="win-min" class="tb" title="Minimize" aria-label="Minimize" onclick={() => send("minimize")}>
        <svg viewBox="0 0 16 16"><path d="M3.5 8h9"/></svg>
      </button>
      <button id="win-max" class="tb" title={model.maximized ? "Restore" : "Maximize"} aria-label="Maximize" onclick={() => send("maximize")}>
        <svg class="max-icon" viewBox="0 0 16 16"><rect x="3.5" y="3.5" width="9" height="9" rx="1.75"/></svg>
        <svg class="restore-icon" viewBox="0 0 16 16"><rect x="3.25" y="5.25" width="7.5" height="7.5" rx="1.5"/><path d="M5.75 3.25h5.5a1.5 1.5 0 0 1 1.5 1.5v5.5"/></svg>
      </button>
      <button id="win-close" class="tb" title="Close" aria-label="Close" onclick={() => send("close")}>
        <svg viewBox="0 0 16 16"><path d="M4.25 4.25l7.5 7.5M11.75 4.25l-7.5 7.5"/></svg>
      </button>
    </div>
  </div>

  <!-- The agent is working in this card's tab: a thin gradient line runs along the bottom edge. -->
  <Progress.Root value={null} aria-label="Agent working">
    {#snippet child({ props })}<div {...props} id="progress"></div>{/snippet}
  </Progress.Root>
</header>
