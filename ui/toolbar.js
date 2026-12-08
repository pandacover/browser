// Toolbar across the top of a page card: the sidebar button (while the sidebar is hidden),
// back, forward, reload, the omnibox (with copy link inside it), the bookmark star, Split,
// the Agent button (last card only) and the window buttons (last card only).
// Each card has its own; the Rust host sends each one {type:"state"} for the tab in its card,
// and every command it sends back acts on that tab (making it the active one first).
// Nothing here re-lays out for nothing: every render only writes what changed.

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

const $ = (sel) => document.querySelector(sel);
const backBtn = $("#back");
const forwardBtn = $("#forward");
const reloadBtn = $("#reload");
const retryBtn = $("#retry-page");
const pageError = $("#page-error");
const address = $("#address");
const addressText = $("#address-text");
const addressHost = $("#address-host");
const addressProfile = $("#address-profile");
const addressPath = $("#address-path");
const siteIcon = $("#site-icon");
const copyBtn = $("#copy-link");
const bookmarkBtn = $("#bookmark");
const splitBtn = $("#split");
const toggleBtn = $("#toggle-sidebar");
const agentBtn = $("#agent-button");
const agentLabel = $("#agent-label");
const pageBtn = $("#page-item");
const pageLabel = $("#page-item-label");

// On macOS the shortcuts use ⌘. Hints are written the Windows way and translated here
// (the same table as ui/chrome.js).
const MAC = /^Mac/.test(navigator.platform);
const MAC_KEYS = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
const keys = (hint) => (MAC ? MAC_KEYS.reduce((text, [from, to]) => text.replace(from, to), hint) : hint);

/**
 * tab: {url, loading, canBack, canForward, newTab} or null; inactive: the other card of a split;
 * sidebarButton: show the sidebar button (the sidebar is hidden or slid out);
 * windowButtons / agentButton: whether this toolbar has them (the last card);
 * agent: "off" | "open" | "busy" | "attn"; running: the agent is working in this card's tab;
 * split: optional, the tab is in split view; sidebar: docked, hidden or peek;
 * pageItem: {label} on pages a site skill knows (the page button; "" shows its icon only), or null.
 */
let state = {
  tab: null, bookmarked: false, inactive: false, color: "",
  sidebarButton: false, windowButtons: false, agentButton: false, agent: "off", running: false,
  sidebar: "docked", maximized: false,
};

const ICONS = {
  lock: '<svg viewBox="0 0 16 16"><rect x="3.5" y="7" width="9" height="6.5" rx="1.75"/><path d="M5.5 7V5.25a2.5 2.5 0 0 1 5 0V7"/></svg>',
  info: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M8 7.5v3.5M8 5h0"/></svg>',
  search: '<svg viewBox="0 0 16 16"><circle cx="7.25" cy="7.25" r="4.5"/><path d="M10.5 10.5L13.5 13.5"/></svg>',
};
const AGENT_LABELS = { off: "Agent", open: "Agent", busy: "Agent", attn: "Needs you" };
const AGENT_TITLES = { off: "Open the agent (Ctrl+J)", open: "Close the agent (Ctrl+J)", busy: "The agent is working (Ctrl+J)", attn: "The agent needs you (Ctrl+J)" };

host.addEventListener("message", (event) => {
  const msg = event.data;
  if (msg.type === "state") {
    state = msg;
    render();
  }
});

/** The omnibox shows the site, like "example.com", then the path, muted. */
function splitUrl(url) {
  try {
    const u = new URL(url);
    if (u.protocol === "https:" || u.protocol === "http:") {
      const path = u.pathname + u.search;
      return [u.host.replace(/^www\./, ""), path === "/" ? "" : path];
    }
    if (u.protocol === "file:") return [decodeURIComponent(u.pathname.split("/").pop() || url), ""];
  } catch {}
  return [url, ""];
}

const setText = (el, text) => { if (el.textContent !== text) el.textContent = text; };
const setAttr = (el, name, value) => { if (el.getAttribute(name) !== value) el.setAttribute(name, value); };
const setTitle = (el, title) => { if (el.title !== title) el.title = title; };
const setDisabled = (el, disabled) => { if (el.disabled !== disabled) el.disabled = disabled; };

function render() {
  const tab = state.tab;
  const body = document.body.classList;
  body.toggle("inactive", !!state.inactive);
  body.toggle("sidebar-button", !!state.sidebarButton);
  body.toggle("window-buttons", !!state.windowButtons);
  body.toggle("agent-button", !!state.agentButton);
  body.toggle("running", !!state.running);
  body.toggle("maximized", !!state.maximized);
  const space = state.color || "";
  if (document.documentElement.style.getPropertyValue("--space") !== space) document.documentElement.style.setProperty("--space", space);
  setTitle(toggleBtn, keys(state.sidebar === "peek" ? "Keep sidebar open (Ctrl+S)" : state.sidebar === "docked" ? "Hide sidebar (Ctrl+S)" : "Show sidebar (Ctrl+S)"));
  setTitle($("#win-max"), state.maximized ? "Restore" : "Maximize");

  setDisabled(backBtn, !tab?.canBack);
  setDisabled(forwardBtn, !tab?.canForward);
  const loading = !!tab?.loading && !tab?.newTab;
  reloadBtn.classList.toggle("loading", loading);
  setTitle(reloadBtn, loading ? "Stop" : keys("Reload (F5)"));

  const url = tab?.url || "";
  const error = tab?.error || "";
  if (reloadBtn.hidden !== !!error) reloadBtn.hidden = !!error;
  if (retryBtn.hidden !== !error) retryBtn.hidden = !error;
  setTitle(retryBtn, error ? keys(`${error}. Retry (F5)`) : "");
  setText(pageError, error);
  const [hostText, pathText] = url && !error ? splitUrl(url) : ["", ""];
  setText(addressHost, hostText);
  setText(addressPath, pathText);
  addressText.classList.toggle("empty", !hostText && !error);
  // A tab in another profile (16) says which, before its site.
  const profile = hostText ? tab?.profile?.name || "" : "";
  setText(addressProfile, profile ? `${profile} · ` : "");
  if (addressProfile.style.getPropertyValue("--profile") !== (tab?.profile?.color || "")) addressProfile.style.setProperty("--profile", tab?.profile?.color || "");
  setTitle(address, `${profile ? `${profile} · ` : ""}${url || "Search or enter address"} (${keys("Ctrl+L")})`);
  setDisabled(copyBtn, !url);
  setDisabled(bookmarkBtn, !url);
  bookmarkBtn.classList.toggle("on", !!state.bookmarked);
  setTitle(bookmarkBtn, keys(state.bookmarked ? "Remove bookmark (Ctrl+D)" : "Bookmark this page (Ctrl+D)"));
  splitBtn.classList.toggle("on", !!state.split);

  const agent = AGENT_LABELS[state.agent] ? state.agent : "off";
  setAttr(agentBtn, "data-agent", agent);
  setText(agentLabel, AGENT_LABELS[agent]);
  setTitle(agentBtn, keys(AGENT_TITLES[agent]));
  setAttr(agentBtn, "aria-pressed", String(agent === "open"));

  const item = state.pageItem;
  if (pageBtn.hidden !== !item) pageBtn.hidden = !item;
  const label = (item && item.label) || "";
  setText(pageLabel, label);
  pageBtn.classList.toggle("word", !!label);
  setAttr(pageBtn, "aria-label", label || "Ask the agent about this page");

  let icon = "search";
  let cls = "";
  if (url.startsWith("https:")) icon = "lock";
  else if (url.startsWith("http:")) {
    icon = "info";
    cls = "insecure";
  } else if (url) icon = "info";
  // Only touch the DOM when the icon changes, so it never redraws for nothing.
  if (siteIcon.dataset.icon !== icon + cls) {
    siteIcon.dataset.icon = icon + cls;
    siteIcon.className = cls;
    siteIcon.innerHTML = ICONS[icon];
  }
  setTitle(siteIcon, icon === "lock" ? "Connection is secure" : url.startsWith("http:") ? "Not secure" : "");
}

// ------------------------------------------------------------------ buttons

toggleBtn.addEventListener("click", () => send("toggleSidebar"));
$("#win-min").addEventListener("click", () => send("minimize"));
$("#win-max").addEventListener("click", () => send("maximize"));
$("#win-close").addEventListener("click", () => send("close"));
backBtn.addEventListener("click", () => send("back"));
forwardBtn.addEventListener("click", () => send("forward"));
reloadBtn.addEventListener("click", () => send(reloadBtn.classList.contains("loading") ? "stop" : "reload"));
retryBtn.addEventListener("click", () => send("reload"));
address.addEventListener("click", () => send("openCommandBar"));
bookmarkBtn.addEventListener("click", () => send("toggleBookmark"));
splitBtn.addEventListener("click", () => send("toggleSplit"));
agentBtn.addEventListener("click", () => send("toggleAgent"));
pageBtn.addEventListener("click", () => send("pageItem"));

copyBtn.addEventListener("click", async () => {
  const url = state.tab?.url;
  if (!url) return;
  try {
    await navigator.clipboard.writeText(url);
  } catch {
    return;
  }
  copyBtn.classList.add("done");
  copyBtn.title = "Copied";
  clearTimeout(copyBtn.timer);
  copyBtn.timer = setTimeout(() => {
    copyBtn.classList.remove("done");
    copyBtn.title = "Copy link";
  }, 1200);
});

// Empty space in the toolbar starts a native window drag or toggles maximization.
$("#toolbar").addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button, #omnibox")) return;
  send(e.detail === 2 ? "maximize" : "dragWindow");
});

document.addEventListener("keydown", (e) => {
  // Ctrl+Shift+F5 reloads the browser's UI, for quick iteration on ui/ files.
  if (e.key === "F5" && e.ctrlKey && e.shiftKey) {
    e.preventDefault();
    send("reloadUi");
  }
});
document.addEventListener("contextmenu", (e) => e.preventDefault());

if (MAC) {
  document.body.classList.add("mac");
  for (const el of document.querySelectorAll("[title]")) el.title = keys(el.title);
}

render();
send("ready");
