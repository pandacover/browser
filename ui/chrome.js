// Sidebar logic. The Rust host owns all state; it sends {type:"state"} snapshots and this
// file renders them. User actions are sent back as {cmd: ...} messages. The page cards'
// toolbars (the sidebar button, back, forward, reload, the omnibox, the window buttons) are
// ui/toolbar.js.

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

const $ = (sel) => document.querySelector(sel);
const tabsEl = $("#tabs");
const todayEl = $("#today");
const template = $("#tab-template");
const peekToggle = $("#peek-toggle");
const spaceSelector = $("#space-selector");
const spaceName = $("#space-name");
const spaceRename = $("#space-rename");
const spaceList = $("#space-list");
const menu = $("#menu");

// Must match SPACE_COLORS in src/browser.rs.
const SPACE_COLORS = ["#5b6cf0", "#e5484d", "#30a46c", "#f08c2e", "#8e4ec6", "#0d9fb8", "#d6409f", "#71717a"];

// On macOS the shortcuts use ⌘ (⌃ for spaces), and the window has its own traffic lights
// at the top left (body.mac makes room for them). Hints are written the Windows way and translated here.
const MAC = /^Mac/.test(navigator.platform);
const MAC_KEYS = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
const keys = (hint) => (MAC ? MAC_KEYS.reduce((text, [from, to]) => text.replace(from, to), hint) : hint);

let state = { active: null, tabs: [], space: null, spaces: [], sidebar: "docked", maximized: false, commandBar: false };
const tabEls = new Map(); // tab id -> element
let drag = null;
// Tabs that appear after the first render animate in, but not when the list is replaced by
// another space's (that would fade the whole list in on every switch).
let renderedSpace = null;
let renameNewSpace = false; // the "+" button was clicked: rename the space it makes

host.addEventListener("message", (event) => {
  const msg = event.data;
  if (msg.type === "state") {
    const previousSpace = state.space;
    state = msg;
    render();
    if (renameNewSpace && state.space !== previousSpace) {
      renameNewSpace = false;
      startRename();
    }
  }
});

// ------------------------------------------------------------------ rendering

function currentSpace() {
  return state.spaces.find((s) => s.id === state.space) || null;
}

function tabTitle(tab) {
  if (tab.newTab) return "New Tab";
  if (tab.title) return tab.title;
  try {
    return new URL(tab.url).host || tab.url;
  } catch {
    return tab.url || "Loading…";
  }
}

function render() {
  document.body.classList.toggle("peek", state.sidebar === "peek");
  document.body.classList.toggle("has-today", state.tabs.some((t) => !t.pinned));
  // Where the card toolbar's sidebar button is, for #peek-toggle (and the title row).
  const root = document.documentElement.style;
  if (state.cardLeft != null) root.setProperty("--card-left", `${state.cardLeft}px`);
  if (state.cardTop != null) root.setProperty("--card-top", `${state.cardTop}px`);
  renderSpaces();
  renderTabs();
}

function renderSpaces() {
  const space = currentSpace();
  document.documentElement.style.setProperty("--space", space?.color || "");
  if (space && spaceName.textContent !== space.name) spaceName.textContent = space.name;
  spaceSelector.title = space ? `${space.name}: switch space` : "Switch space";

  // Rebuild only when the spaces themselves changed; switching only moves the "current" mark,
  // so the dots transition and the button under the pointer keeps its hover.
  const key = JSON.stringify(state.spaces);
  if (spaceList.dataset.key !== key) {
    spaceList.dataset.key = key;
    buildSpaceButtons();
  }
  for (const button of spaceList.children) {
    const current = Number(button.dataset.id) === state.space;
    button.classList.toggle("current", current);
    button.setAttribute("aria-selected", current);
  }
}

function buildSpaceButtons() {
  spaceList.replaceChildren(
    ...state.spaces.map((s, i) => {
      const button = document.createElement("button");
      button.className = "space-button";
      button.dataset.id = s.id;
      button.title = i < 9 ? `${s.name} (${keys(`Alt+${i + 1}`)})` : s.name;
      button.setAttribute("role", "tab");
      button.setAttribute("aria-label", s.name);
      button.style.setProperty("--color", s.color);
      const dot = document.createElement("span");
      dot.className = "dot";
      button.append(dot);
      button.addEventListener("click", () => send("switchSpace", { space: s.id }));
      button.addEventListener("dblclick", () => s.id === state.space && startRename());
      button.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        openSpaceMenu(s, e.clientX, e.clientY);
      });
      return button;
    }),
  );
}

function renderTabs() {
  const seen = new Set();
  const shownPair = state.splitShown ? state.tabs.filter((t) => t.split).map((t) => t.id) : [];
  const ordered = [];
  const animate = renderedSpace !== null && renderedSpace === state.space;
  for (const tab of state.tabs) {
    seen.add(tab.id);
    let el = tabEls.get(tab.id);
    if (!el) {
      el = createTabElement(tab.id);
      tabEls.set(tab.id, el);
      if (animate) {
        el.classList.add("entering");
        el.addEventListener("animationend", () => el.classList.remove("entering"), { once: true });
      }
    }
    const title = tabTitle(tab);
    const titleEl = el.querySelector(".tab-title");
    if (titleEl.textContent !== title) titleEl.textContent = title;
    el.title = tab.suspended ? `${title}\n(Sleeping to save memory)` : title;
    el.classList.toggle("active", tab.id === state.active);
    el.classList.toggle("split-partner", tab.id !== state.active && shownPair.includes(tab.id));
    el.classList.toggle("in-split", !!tab.split);
    el.classList.toggle("loading", tab.loading && !tab.newTab);
    el.classList.toggle("suspended", tab.suspended);
    el.classList.toggle("pinned", !!tab.pinned);
    el.classList.toggle("unloaded", !!tab.unloaded);
    el.classList.toggle("away", !!tab.awayFromPin && !tab.unloaded);
    el.classList.toggle("audible", !!tab.audible);
    el.classList.toggle("muted", !!tab.muted);
    el.classList.toggle("blank", !!tab.newTab);
    el.querySelector(".tab-audio").title = tab.muted ? "Unmute tab" : "Mute tab";
    const pin = el.querySelector(".tab-pin");
    pin.title = tab.pinned ? "Unpin tab" : "Pin tab";
    pin.setAttribute("aria-label", pin.title);
    el.querySelector(".tab-close").title = keys(tab.pinned ? "Unload tab (Ctrl+W)" : "Close tab (Ctrl+W)");
    el.setAttribute("aria-selected", tab.id === state.active);

    const img = el.querySelector(".favicon");
    const favicon = tab.favicon || "";
    if (img.dataset.src !== favicon) {
      img.dataset.src = favicon;
      img.classList.toggle("missing", !favicon);
      if (favicon) img.src = favicon;
      else img.removeAttribute("src");
    }
    ordered.push(el);
  }
  // Pinned tabs above the today line, the rest below it.
  const pinnedCount = state.tabs.filter((t) => t.pinned).length;
  ordered.splice(pinnedCount, 0, todayEl);

  // Keep DOM order in sync with the host's order (skip while dragging).
  if (!drag) {
    ordered.forEach((el, index) => {
      if (tabsEl.children[index] !== el) tabsEl.insertBefore(el, tabsEl.children[index] || null);
    });
  }
  for (const [id, el] of tabEls) {
    if (!seen.has(id)) {
      el.remove();
      tabEls.delete(id);
    }
  }
  tabEls.get(state.active)?.scrollIntoView({ block: "nearest" });
  renderedSpace = state.space;
}

function createTabElement(id) {
  const el = template.content.firstElementChild.cloneNode(true);
  el.dataset.id = id;
  const img = el.querySelector(".favicon");
  img.addEventListener("error", () => img.classList.add("missing"));
  img.addEventListener("load", () => img.classList.remove("missing"));

  el.querySelector(".tab-audio").addEventListener("click", (e) => {
    e.stopPropagation();
    send("toggleMute", { id });
  });
  el.querySelector(".tab-home").addEventListener("click", (e) => {
    e.stopPropagation();
    send("resetPin", { id });
  });
  el.querySelector(".tab-close").addEventListener("click", (e) => {
    e.stopPropagation();
    send("closeTab", { id });
  });
  el.querySelector(".tab-pin").addEventListener("click", (e) => {
    e.stopPropagation();
    send(el.classList.contains("pinned") ? "unpin" : "pin", { id });
  });
  el.querySelector(".tab-unsplit").addEventListener("click", (e) => {
    e.stopPropagation();
    send("separate");
  });
  el.addEventListener("auxclick", (e) => {
    if (e.button === 1) send("closeTab", { id }); // middle click
  });
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target.closest(".tab-close, .tab-audio, .tab-home, .tab-pin, .tab-unsplit")) return;
    send("activate", { id });
    startDrag(e, el, id);
  });
  el.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const tab = state.tabs.find((t) => t.id === id);
    if (tab) openTabMenu(tab, e.clientX, e.clientY);
  });
  return el;
}

// ------------------------------------------------------------------ tab dragging

function startDrag(e, el, id) {
  drag = { el, id, startY: e.clientY, moved: false };
  el.setPointerCapture(e.pointerId);
  el.addEventListener("pointermove", onDragMove);
  el.addEventListener("pointerup", endDrag, { once: true });
  el.addEventListener("pointercancel", endDrag, { once: true });
}

function onDragMove(e) {
  if (!drag) return;
  const dy = e.clientY - drag.startY;
  if (!drag.moved && Math.abs(dy) < 5) return;
  drag.moved = true;
  drag.el.classList.add("dragging");

  // Swap with a neighbour (a tab, or the today line) once the pointer passes its midpoint.
  const siblings = [...tabsEl.children];
  const index = siblings.indexOf(drag.el);
  const next = siblings[index + 1];
  const prev = siblings[index - 1];
  const step = (other) => other.offsetHeight + 2; // + row gap
  if (next && e.clientY > next.getBoundingClientRect().top + next.offsetHeight / 2) {
    tabsEl.insertBefore(next, drag.el);
    drag.startY += step(next);
  } else if (prev && e.clientY < prev.getBoundingClientRect().top + prev.offsetHeight / 2) {
    tabsEl.insertBefore(drag.el, prev);
    drag.startY -= step(prev);
  }
  drag.el.style.transform = `translateY(${e.clientY - drag.startY}px)`;
}

function endDrag() {
  if (!drag) return;
  const { el, id, moved } = drag;
  el.removeEventListener("pointermove", onDragMove);
  el.classList.remove("dragging");
  el.style.transform = "";
  drag = null;
  if (!moved) return;
  // Above the today line is pinned; positions count within each section.
  const children = [...tabsEl.children];
  const index = children.indexOf(el);
  const line = children.indexOf(todayEl);
  const pinned = index < line;
  send("moveTab", { id, to: pinned ? index : index - line - 1, pinned });
}

// ------------------------------------------------------------------ menus

/**
 * Show a menu at (x, y). Items: {label, run, disabled?, danger?, color?, checked?, hint?}, "-"
 * for a line, or {swatches: [colors], selected, pick(color)}. `owner` is the button that opened
 * it, if any (marked expanded while it's open; clicking it again closes the menu).
 */
function openMenu(x, y, items, owner = null) {
  menu.replaceChildren(
    ...items.map((item) => {
      if (item === "-") {
        const sep = document.createElement("div");
        sep.className = "menu-sep";
        return sep;
      }
      if (item.swatches) {
        const row = document.createElement("div");
        row.className = "menu-swatches";
        for (const color of item.swatches) {
          const swatch = document.createElement("button");
          swatch.className = "swatch" + (color === item.selected ? " selected" : "");
          swatch.style.setProperty("--color", color);
          swatch.setAttribute("aria-label", color);
          swatch.addEventListener("click", () => {
            closeMenu();
            item.pick(color);
          });
          row.append(swatch);
        }
        return row;
      }
      const button = document.createElement("button");
      button.className = "menu-item" + (item.danger ? " danger" : "") + (item.checked ? " checked" : "");
      button.setAttribute("role", item.checked != null ? "menuitemradio" : "menuitem");
      if (item.checked != null) button.setAttribute("aria-checked", !!item.checked);
      if (item.color) {
        const dot = document.createElement("span");
        dot.className = "menu-dot";
        dot.style.setProperty("--color", item.color);
        button.append(dot);
      }
      const label = document.createElement("span");
      label.className = "menu-label";
      label.textContent = item.label;
      button.append(label);
      if (item.hint) {
        const hint = document.createElement("span");
        hint.className = "menu-hint";
        hint.textContent = item.hint;
        button.append(hint);
      }
      button.disabled = !!item.disabled;
      button.addEventListener("click", () => {
        closeMenu();
        item.run();
      });
      return button;
    }),
  );
  menu.hidden = false;
  menuOwner = owner;
  owner?.setAttribute("aria-expanded", "true");
  // Keep it inside the sidebar.
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(6, Math.min(x, innerWidth - r.width - 6))}px`;
  menu.style.top = `${Math.max(6, Math.min(y, innerHeight - r.height - 6))}px`;
}

let menuOwner = null;
// The button whose press just closed its own menu: its click mustn't open it again.
let closedByOwner = null;

function closeMenu() {
  menu.hidden = true;
  menuOwner?.setAttribute("aria-expanded", "false");
  menuOwner = null;
}

document.addEventListener("pointerdown", (e) => {
  closedByOwner = null;
  if (!menu.hidden && !menu.contains(e.target)) {
    if (menuOwner?.contains(e.target)) closedByOwner = menuOwner;
    closeMenu();
  }
}, true);
window.addEventListener("blur", closeMenu);
$("#tab-list").addEventListener("scroll", closeMenu);

function openTabMenu(tab, x, y) {
  const items = [];
  items.push(tab.pinned
    ? { label: "Unpin", run: () => send("unpin", { id: tab.id }) }
    : { label: "Pin", run: () => send("pin", { id: tab.id }), disabled: tab.newTab });
  if (tab.pinned && tab.awayFromPin && !tab.unloaded) {
    items.push({ label: "Back to the pinned page", run: () => send("resetPin", { id: tab.id }) });
    items.push({ label: "Pin this page instead", run: () => send("setPinHere", { id: tab.id }) });
  }
  items.push("-");
  if (tab.split) items.push({ label: "Separate split view", run: () => send("separate") });
  else if (tab.id !== state.active) items.push({ label: "Open in split view", run: () => send("splitWith", { id: tab.id }) });
  else items.push({ label: keys("Split view (Ctrl+\\)"), run: () => send("toggleSplit") });
  for (const space of state.spaces) {
    if (space.id !== state.space) items.push({ label: `Move to ${space.name}`, run: () => send("moveToSpace", { id: tab.id, space: space.id }) });
  }
  if (tab.url) items.push({ label: "Copy link", run: () => navigator.clipboard.writeText(tab.url).catch(() => {}) });
  items.push("-");
  if (tab.pinned) {
    if (!tab.unloaded) items.push({ label: "Unload", run: () => send("closeTab", { id: tab.id }) });
    items.push({ label: "Remove pinned tab", danger: true, run: () => {
      send("unpin", { id: tab.id });
      send("closeTab", { id: tab.id });
    } });
  } else {
    items.push({ label: "Close tab", run: () => send("closeTab", { id: tab.id }) });
  }
  openMenu(x, y, items.filter((item, i, all) => item !== "-" || (i > 0 && all[i - 1] !== "-")));
}

function openSpaceMenu(space, x, y) {
  openMenu(x, y, [
    { label: "Rename", run: () => {
      if (space.id !== state.space) send("switchSpace", { space: space.id });
      renameNewSpace = space.id !== state.space;
      if (space.id === state.space) startRename();
    } },
    { swatches: SPACE_COLORS, selected: space.color, pick: (color) => send("spaceColor", { space: space.id, color }) },
    "-",
    { label: "New space", run: newSpace },
    { label: "Delete space", danger: true, disabled: state.spaces.length < 2, run: () => {
      // Nothing is lost (its tabs go to the archive), but it's a big change.
      if (confirm(`Delete the space "${space.name}"? Its tabs move to the archive.`)) send("deleteSpace", { space: space.id });
    } },
  ]);
}

/** The space selector's menu: every space (the current one checked), then rename and new. */
function openSpaceSelector() {
  const r = spaceSelector.getBoundingClientRect();
  const items = state.spaces.map((s, i) => ({
    label: s.name,
    color: s.color,
    checked: s.id === state.space,
    hint: i < 9 ? keys(`Alt+${i + 1}`) : "",
    run: () => s.id !== state.space && send("switchSpace", { space: s.id }),
  }));
  items.push("-", { label: "Rename space", run: startRename }, { label: "New space", run: newSpace });
  openMenu(r.left, r.bottom + 4, items, spaceSelector);
  // Centered under the selector (openMenu keeps it inside the sidebar).
  const width = menu.getBoundingClientRect().width;
  menu.style.left = `${Math.max(6, Math.min(r.left + r.width / 2 - width / 2, innerWidth - width - 6))}px`;
}

spaceSelector.addEventListener("click", () => {
  if (closedByOwner === spaceSelector) {
    closedByOwner = null;
    return;
  }
  openSpaceSelector();
});
spaceSelector.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  const space = currentSpace();
  if (space) openSpaceMenu(space, e.clientX, e.clientY);
});

function newSpace() {
  renameNewSpace = true;
  send("newSpace");
}

// ------------------------------------------------------------------ renaming a space

function startRename() {
  const space = currentSpace();
  if (!space) return;
  spaceRename.value = space.name;
  spaceSelector.hidden = true;
  spaceRename.hidden = false;
  spaceRename.focus();
  spaceRename.select();
}

function endRename(save) {
  if (spaceRename.hidden) return;
  const name = spaceRename.value.trim();
  spaceRename.hidden = true;
  spaceSelector.hidden = false;
  if (save && name && name !== currentSpace()?.name) {
    spaceName.textContent = name;
    send("renameSpace", { space: state.space, name });
  }
}

spaceRename.addEventListener("keydown", (e) => {
  if (e.key === "Enter") endRename(true);
  else if (e.key === "Escape") endRename(false);
  else return;
  e.preventDefault();
  send("focusContent");
});
spaceRename.addEventListener("blur", () => endRename(true));

// ------------------------------------------------------------------ sidebar resizing

const handle = $("#resize-handle");
handle.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  handle.setPointerCapture(e.pointerId);
  let pending = false;
  const move = (ev) => {
    if (pending) return;
    pending = true;
    requestAnimationFrame(() => {
      pending = false;
      send("sidebarWidth", { width: ev.clientX });
    });
  };
  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", () => handle.removeEventListener("pointermove", move), { once: true });
});

// ------------------------------------------------------------------ buttons

peekToggle.addEventListener("click", () => send("toggleSidebar"));
$("#new-tab").addEventListener("click", () => send("newTab"));
$("#list-fill").addEventListener("dblclick", () => send("newTab"));
$("#clear-today").addEventListener("click", () => send("clearToday"));
$("#archive").addEventListener("click", () => send("openArchive"));
$("#new-space").addEventListener("click", newSpace);

// The top row is the window's title bar. WebView2 normally handles `app-region: drag`
// itself and this page never sees the click; if it does, ask the host to move the window.
$("#topbar").addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button, input")) return;
  send(e.detail === 2 ? "maximize" : "dragWindow");
});

document.addEventListener("keydown", (e) => {
  // Ctrl+Shift+F5 reloads this UI, for quick iteration on ui/ files.
  if (e.key === "F5" && e.ctrlKey && e.shiftKey) {
    e.preventDefault();
    send("reloadUi");
  } else if (e.key === "Escape" && !menu.hidden) {
    closeMenu();
  }
});
document.addEventListener("contextmenu", (e) => {
  if (e.target !== spaceRename) e.preventDefault();
});

if (MAC) {
  document.body.classList.add("mac");
  // The hints written into the page (and the tab template) at load.
  for (const root of [document, template.content]) {
    for (const el of root.querySelectorAll("[title]")) el.title = keys(el.title);
    for (const el of root.querySelectorAll("kbd")) el.textContent = keys(el.textContent);
  }
}

send("ready");
