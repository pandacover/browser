// Toolbar across the top of a page card: the sidebar button (first card only), back, forward,
// reload, the omnibox (with copy link inside it), the bookmark star beside it, the extensions
// button (a placeholder for now) and the window buttons (last card only).
// Each card has its own; the Rust host sends each one {type:"state"} for the tab in its card,
// and every command it sends back acts on that tab (making it the active one first).

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

const $ = (sel) => document.querySelector(sel);
const backBtn = $("#back");
const forwardBtn = $("#forward");
const reloadBtn = $("#reload");
const address = $("#address");
const addressText = $("#address-text");
const siteIcon = $("#site-icon");
const copyBtn = $("#copy-link");
const bookmarkBtn = $("#bookmark");
const toggleBtn = $("#toggle-sidebar");

// On macOS the shortcuts use ⌘. Hints are written the Windows way and translated here
// (the same table as ui/chrome.js).
const MAC = /^Mac/.test(navigator.platform);
const MAC_KEYS = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
const keys = (hint) => (MAC ? MAC_KEYS.reduce((text, [from, to]) => text.replace(from, to), hint) : hint);

/**
 * tab: {url, loading, canBack, canForward, newTab} or null; inactive: the other card of a split;
 * sidebarButton / windowButtons: whether this toolbar has them; sidebar: docked, hidden or peek.
 */
let state = {
  tab: null, bookmarked: false, inactive: false, color: "",
  sidebarButton: false, windowButtons: false, sidebar: "docked", maximized: false,
};

const ICONS = {
  lock: '<svg viewBox="0 0 16 16"><rect x="3.5" y="7" width="9" height="6.5" rx="1.75"/><path d="M5.5 7V5.25a2.5 2.5 0 0 1 5 0V7"/></svg>',
  info: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M8 7.5v3.5M8 5h0"/></svg>',
  search: '<svg viewBox="0 0 16 16"><circle cx="7.25" cy="7.25" r="4.5"/><path d="M10.5 10.5L13.5 13.5"/></svg>',
};

host.addEventListener("message", (event) => {
  const msg = event.data;
  if (msg.type === "state") {
    state = msg;
    render();
  }
});

/** The omnibox shows just the site, like "example.com"; the command bar edits the full URL. */
function displayUrl(url) {
  try {
    const u = new URL(url);
    if (u.protocol === "https:" || u.protocol === "http:") return u.host.replace(/^www\./, "");
    if (u.protocol === "file:") return decodeURIComponent(u.pathname.split("/").pop() || url);
  } catch {}
  return url;
}

function render() {
  const tab = state.tab;
  document.body.classList.toggle("inactive", !!state.inactive);
  document.documentElement.style.setProperty("--space", state.color || "");
  document.body.classList.toggle("sidebar-button", !!state.sidebarButton);
  document.body.classList.toggle("window-buttons", !!state.windowButtons);
  document.body.classList.toggle("maximized", !!state.maximized);
  toggleBtn.title = keys(state.sidebar === "docked" ? "Hide sidebar (Ctrl+S)" : "Show sidebar (Ctrl+S)");
  $("#win-max").title = state.maximized ? "Restore" : "Maximize";

  backBtn.disabled = !tab?.canBack;
  forwardBtn.disabled = !tab?.canForward;
  const loading = !!tab?.loading && !tab?.newTab;
  reloadBtn.classList.toggle("loading", loading);
  reloadBtn.title = loading ? "Stop" : keys("Reload (F5)");

  const url = tab?.url || "";
  const text = url ? displayUrl(url) : "";
  if (addressText.textContent !== text) addressText.textContent = text;
  address.title = `${url || "Search or enter address"} (${keys("Ctrl+L")})`;
  copyBtn.disabled = !url;
  bookmarkBtn.disabled = !url;
  bookmarkBtn.classList.toggle("on", !!state.bookmarked);
  bookmarkBtn.title = keys(state.bookmarked ? "Remove bookmark (Ctrl+D)" : "Bookmark this page (Ctrl+D)");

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
  siteIcon.title = icon === "lock" ? "Connection is secure" : url.startsWith("http:") ? "Not secure" : "";
}

// ------------------------------------------------------------------ buttons

toggleBtn.addEventListener("click", () => send("toggleSidebar"));
$("#win-min").addEventListener("click", () => send("minimize"));
$("#win-max").addEventListener("click", () => send("maximize"));
$("#win-close").addEventListener("click", () => send("close"));
backBtn.addEventListener("click", () => send("back"));
forwardBtn.addEventListener("click", () => send("forward"));
reloadBtn.addEventListener("click", () => send(reloadBtn.classList.contains("loading") ? "stop" : "reload"));
address.addEventListener("click", () => send("openCommandBar"));
bookmarkBtn.addEventListener("click", () => send("toggleBookmark"));
// The extensions button is a placeholder: it sends nothing.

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

// Empty space in the toolbar moves the window. WebView2 normally handles `app-region: drag`
// itself and this page never sees the click; if it does (and always on macOS), ask the host.
$("#toolbar").addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button, #omnibox, #extensions")) return;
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
