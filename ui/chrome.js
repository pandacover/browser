// The Rust host owns the sidebar state. It sends {type:"state"} snapshots and
// {type:"tabMetadata", space, tabs} patches keyed by tab ID. User actions are sent back
// as {cmd: ...} messages. The page cards'
// toolbars (back, forward, reload, the omnibox, Split, Agent, the window buttons) are
// ui/toolbar.js.
// Renders only touch what changed, so the sidebar never re-lays out for nothing.

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

const $ = (sel) => document.querySelector(sel);
const tabsEl = $("#tabs");
const todayEl = $("#today");
const template = $("#tab-template");
const sidebarToggle = $("#sidebar-toggle");
const spaceSelector = $("#space-selector");
const spaceDot = $("#space-dot");
const spaceName = $("#space-name");
const spaceRename = $("#space-rename");
const spaceList = $("#space-list");
const archiveBtn = $("#archive");
const archiveLabel = $("#archive-label");
const archiveCount = $("#archive-count");
const clearTodayLabel = $("#clear-today-label");
const agentGroup = $("#agent-group");
const agentTabsEl = $("#agent-tabs");
const agentToggle = $("#agent-toggle");
const menu = $("#menu");
const updateControl = $("#update-control");
const updateRow = $("#update-row");
const updatesDialog = $("#updates");
const updateAction = $("#updates-action");
let confirmUpdate = false;

// Must match SPACE_COLORS in src/browser.rs.
const SPACE_COLORS = ["#5b6cf0", "#e5484d", "#30a46c", "#f08c2e", "#8e4ec6", "#0d9fb8", "#d6409f", "#71717a"];

// On macOS the shortcuts use ⌘ (⌃ for spaces), and the window has its own traffic lights
// at the top left (body.mac makes room for them). Hints are written the Windows way and translated here.
const MAC = /^Mac/.test(navigator.platform);
const MAC_KEYS = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Shift\+/g, "⇧"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
const keys = (hint) => (MAC ? MAC_KEYS.reduce((text, [from, to]) => text.replace(from, to), hint) : hint);
/** A shortcut as shown in a menu: "Ctrl+Shift+C" reads "Ctrl Shift C" (⌘⇧C on macOS). */
const shortcut = (hint) => keys(hint).replace(/\+(?=.)/g, " ");

const ICONS = {
  split: '<svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10"/></svg>',
  unsplit: '<svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="5" height="10" rx="1.5"/><rect x="9.25" y="3" width="5" height="10" rx="1.5"/></svg>',
  pin: '<svg viewBox="0 0 24 24" style="stroke-width:2.3"><path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>',
  unpin: '<svg viewBox="0 0 24 24" style="stroke-width:2.3"><path d="M12 17v5M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89M2 2l20 20M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/></svg>',
  copy: '<svg viewBox="0 0 16 16"><path d="M6.75 9.25l2.5-2.5M5.5 7.25L4.25 8.5a2.47 2.47 0 0 0 3.5 3.5L9 10.75M7 5.25L8.25 4a2.47 2.47 0 0 1 3.5 3.5L10.5 8.75"/></svg>',
  agent: '<svg viewBox="0 0 16 16"><path d="M2.75 4.75a2 2 0 0 1 2-2h6.5a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2H7.5L4.5 13.5v-2.25a2 2 0 0 1-1.75-2z"/><path d="M5.75 7h.01M8 7h.01M10.25 7h.01" stroke-width="1.9"/></svg>',
  home: '<svg viewBox="0 0 16 16"><path d="M6.25 4.25L3 7.5l3.25 3.25M3.5 7.5h6a3 3 0 0 1 0 6H8"/></svg>',
  here: '<svg viewBox="0 0 16 16"><path d="M3.75 8.25l2.75 2.75 5.75-6"/></svg>',
  sound: '<svg viewBox="0 0 16 16"><path d="M2.75 6.25v3.5h2.5L8.5 12.5v-9L5.25 6.25zM10.75 5.75a3.2 3.2 0 0 1 0 4.5"/></svg>',
  moon: '<svg viewBox="0 0 16 16"><path d="M12.75 9.6A5 5 0 0 1 6.4 3.25a5 5 0 1 0 6.35 6.35z"/></svg>',
  x: '<svg viewBox="0 0 16 16"><path d="M4.25 4.25l7.5 7.5M11.75 4.25l-7.5 7.5"/></svg>',
  stop: '<svg viewBox="0 0 16 16"><rect x="4" y="4" width="8" height="8" rx="1.5"/></svg>',
  shield: '<svg viewBox="0 0 16 16"><path d="M8 2l5 2v3.75c0 3-2.1 5.15-5 6.25-2.9-1.1-5-3.25-5-6.25V4z"/></svg>',
  rename: '<svg viewBox="0 0 16 16"><path d="M9.75 3.75l2.5 2.5M3 13l.6-2.9 7.4-7.4a1.4 1.4 0 0 1 2 0l.3.3a1.4 1.4 0 0 1 0 2l-7.4 7.4z"/></svg>',
  plus: '<svg viewBox="0 0 16 16"><path d="M8 3.25v9.5M3.25 8h9.5"/></svg>',
  folder: '<svg viewBox="0 0 16 16"><path d="M2.25 4.25a1 1 0 0 1 1-1h3l1.5 1.5h5a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-9.5a1 1 0 0 1-1-1z"/></svg>',
  color: '<svg viewBox="0 0 16 16"><rect x="2.25" y="3" width="11.5" height="10" rx="2"/><path d="M8 3v10M8 8h5.75"/></svg>',
  more: '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8h.01M8 8h.01M12.5 8h.01" stroke-width="2.4"/></svg>',
  trash: '<svg viewBox="0 0 16 16"><path d="M2.75 4.5h10.5M6.25 4.5V3.25h3.5V4.5M4.25 4.5l.6 8.25a1 1 0 0 0 1 .9h4.3a1 1 0 0 0 1-.9l.6-8.25"/></svg>',
  profile: '<svg viewBox="0 0 16 16"><circle cx="8" cy="5.75" r="2.75"/><path d="M3 13.25a5 5 0 0 1 10 0"/></svg>',
  signOut: '<svg viewBox="0 0 16 16"><path d="M6.5 13.25H4a1.25 1.25 0 0 1-1.25-1.25V4A1.25 1.25 0 0 1 4 2.75h2.5M10.5 11l3-3-3-3M13.25 8H6.25"/></svg>',
};

let state = { active: null, tabs: [], agent: { tabs: [], working: 0 }, space: null, spaces: [], sidebar: "docked", maximized: false, commandBar: false };
let userTabs = new Map();
/** A tab in the space's list or its Agent group. */
const findTab = (id) => userTabs.get(id) || (state.agent?.tabs || []).find((t) => t.id === id);
const tabEls = new Map(); // tab id -> element
const groupEls = new Map(); // space, section and group -> header
let drag = null;
// Tabs that appear after the first render animate in, but not when the list is replaced by
// another space's (that would fade the whole list in on every switch).
let renderedSpace = null;
let renameNewSpace = false; // the "+" button was clicked: rename the space it makes
let lastFlash = 0; // the archivedFlash last seen
let flashTimer = 0;

host.addEventListener("message", (event) => {
  const msg = event.data;
  if (msg.type === "profileError" || msg.type === "tabGroupError") showNotice(msg.text);
  if (msg.type === "state") {
    const previousSpace = state.space;
    state = msg;
    userTabs = new Map(state.tabs.map((tab) => [tab.id, tab]));
    render();
    if (renameNewSpace && state.space !== previousSpace) {
      renameNewSpace = false;
      startRename();
    }
  } else if (msg.type === "tabMetadata" && msg.space === state.space) {
    // The order and groups stayed the same. Preserve the rows, including any drag in progress.
    for (const tab of msg.tabs) {
      const current = userTabs.get(tab.id);
      if (!current) continue;
      Object.assign(current, tab);
      const row = tabEls.get(tab.id);
      if (row) updateTab(row, current, false);
    }
  }
});

// ------------------------------------------------------------------ rendering

function currentSpace() {
  return state.spaces.find((s) => s.id === state.space) || null;
}

function tabTitle(tab) {
  if (tab.newTab) return "New tab";
  if (tab.title) return tab.title;
  try {
    return new URL(tab.url).host || tab.url;
  } catch {
    return tab.url || "Loading…";
  }
}

const initial = (name) => (name || "?").trim().charAt(0).toUpperCase() || "?";
const setText = (el, text) => { if (el.textContent !== text) el.textContent = text; };
const setTitle = (el, title) => { if (el.title !== title) el.title = title; };

function render() {
  const todayCount = state.tabs.filter((t) => !t.pinned).length;
  document.body.classList.toggle("peek", state.sidebar === "peek");
  document.body.classList.toggle("has-today", todayCount > 0);
  // In peek, where the card's corner is (0, 0 in the flush layout), for the toggle.
  const root = document.documentElement.style;
  if (state.cardLeft != null) root.setProperty("--card-left", `${state.cardLeft}px`);
  if (state.cardTop != null) root.setProperty("--card-top", `${state.cardTop}px`);
  setTitle(sidebarToggle, keys(state.sidebar === "peek" ? "Keep sidebar open (Ctrl+S)" : "Hide sidebar (Ctrl+S)"));
  sidebarToggle.setAttribute("aria-label", state.sidebar === "peek" ? "Keep sidebar open" : "Hide sidebar");
  setText(clearTodayLabel, `Archive ${todayCount}`);
  renderArchive();
  renderSpaces();
  renderTabs();
  renderAgentGroup();
  renderUpdate();
}

const updateIcons = {
  available: '<svg viewBox="0 0 16 16"><path d="M8 2v8m-3-3 3 3 3-3M3 11v2h10v-2"/></svg>',
  downloading: '<svg viewBox="0 0 16 16"><circle class="update-track" cx="8" cy="8" r="6"/><circle class="update-progress" cx="8" cy="8" r="6" pathLength="100" transform="rotate(-90 8 8)"/></svg>',
  ready: '<svg viewBox="0 0 16 16"><path d="M13 7a5 5 0 1 0-.7 4.5M13 3v4H9"/></svg>',
};

function renderUpdate() {
  const update = state.update;
  if (!update) {
    updateControl.hidden = true;
    return;
  }
  const { status, next, percent, error, current, checked, unavailable, notes } = update;
  const label = {
    idle: error ? "Update failed" : "",
    available: `Browser ${next} is out`,
    downloading: `Downloading ${percent}%`,
    ready: "Update ready",
    installing: "Restarting…",
  }[status];
  const detail = {
    idle: "Browser update details",
    available: `Download Browser ${next}`,
    downloading: `Downloading Browser ${next} (${percent}%)`,
    ready: `Restart to install Browser ${next}`,
    installing: `Installing Browser ${next}`,
  }[status];
  updateControl.hidden = !label;
  if (label) {
    const icon = status === "installing" || status === "idle" ? "ready" : status;
    const iconEl = $("#update-icon");
    if (iconEl.dataset.icon !== icon) {
      iconEl.dataset.icon = icon;
      iconEl.innerHTML = updateIcons[icon];
    }
    iconEl.style.setProperty("--update-percent", percent);
    setText($("#update-label"), label);
    setText($("#update-detail"), detail);
    setText($("#update-notes"), notes || "");
    setText($("#update-help"), error || (status === "ready" ? "Also installs when you quit." : ""));
    updateRow.setAttribute("aria-label", detail);
    updateRow.setAttribute("aria-disabled", String(status === "installing" || status === "downloading"));
    updateRow.setAttribute("aria-busy", String(status === "installing" || status === "downloading"));
  }

  if (status !== "ready") confirmUpdate = false;
  const summary = {
    unsupported: unavailable,
    idle: error ? "" : checked ? "Browser is up to date." : "",
    checking: "Checking for updates…",
    available: `Browser ${next} is available.`,
    downloading: `Downloading Browser ${next} (${percent}%)…`,
    ready: confirmUpdate ? "Browser will reopen with your saved tabs. Running tasks will stop." : "Restart now, or the update installs when you quit.",
    installing: "Installing the update…",
  }[status];
  const action = {
    idle: "Check for updates",
    available: "Download",
    ready: confirmUpdate ? "Restart" : "Restart to update",
  }[status];
  setText($("#updates-title"), confirmUpdate ? `Restart to install ${next}?` : "Browser updates");
  setText($("#updates-version"), `Browser ${current}`);
  setText($("#updates-summary"), summary || "");
  setText($("#updates-notes"), notes || "");
  $("#updates-notes").hidden = !notes || confirmUpdate;
  setText($("#updates-error"), error || "");
  $("#updates-error").hidden = !error;
  setText($("#updates-close"), confirmUpdate ? "Cancel" : "Close");
  setText(updateAction, action || "");
  updateAction.hidden = !action;
}

function openUpdates(confirmRestart = false) {
  confirmUpdate = confirmRestart;
  renderUpdate();
  if (!updatesDialog.open) updatesDialog.showModal();
  $("#updates-close").focus();
}

updateRow.addEventListener("click", () => {
  if (state.update?.status === "available") {
    send("downloadUpdate");
  } else if (state.update?.status === "ready") {
    openUpdates(true);
  } else if (state.update?.status === "idle" && state.update.error) {
    openUpdates();
  }
});
updateAction.addEventListener("click", () => {
  switch (state.update?.status) {
    case "idle": send("checkUpdate"); break;
    case "available": send("downloadUpdate"); break;
    case "ready":
      if (confirmUpdate) send("restartForUpdate");
      else openUpdates(true);
      break;
  }
});

function renderArchive() {
  const count = state.archiveCount;
  const flash = state.archivedFlash || 0;
  if (flash && flash !== lastFlash) {
    archiveBtn.classList.add("flash");
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => {
      archiveBtn.classList.remove("flash");
      renderArchive();
    }, 1800);
  }
  lastFlash = flash;
  const flashing = archiveBtn.classList.contains("flash");
  setText(archiveLabel, flashing ? "Archived" : "Archive");
  setText(archiveCount, typeof count === "number" ? String(count) : "");
  setTitle(archiveBtn, typeof count === "number" ? `Archived tabs (${count})` : "Archived tabs");
}

function renderSpaces() {
  const space = currentSpace();
  document.documentElement.style.setProperty("--space", space?.color || "");
  if (space) {
    setText(spaceName, space.name);
    setText(spaceDot, initial(space.name));
  }
  setTitle(spaceSelector, space ? `${space.name}: spaces` : "Spaces");

  // Rebuild only when the spaces themselves changed; switching only moves the "current" mark,
  // so the button under the pointer keeps its hover.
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
      button.textContent = initial(s.name);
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

/** The row for a tab, made if it's new (sliding in when the space was already on show). */
function tabRow(tab, animate) {
  let el = tabEls.get(tab.id);
  const isNew = !el;
  if (!el) {
    el = createTabElement(tab.id);
    tabEls.set(tab.id, el);
    if (animate) {
      el.classList.add("entering");
      el.addEventListener("animationend", () => el.classList.remove("entering"), { once: true });
    }
  }
  updateTab(el, tab, isNew);
  return el;
}

function renderTabs() {
  const seen = new Set();
  const seenGroups = new Set();
  const ordered = [];
  const animate = renderedSpace !== null && renderedSpace === state.space;
  const groups = state.tabGroups || [];
  const collapsed = new Set(state.collapsedTabGroups || []);
  const counts = new Map(groups.map((name) => [name, 0]));
  for (const { group } of state.tabs) {
    if (counts.has(group)) counts.set(group, counts.get(group) + 1);
  }
  const pinnedGroups = new Set(state.tabs.filter((t) => t.pinned).map((t) => t.group));
  for (const pinned of [true, false]) {
    if (!pinned) ordered.push(todayEl);
    const members = new Map(groups.map((name) => [name, []]));
    for (const tab of state.tabs.filter((t) => !!t.pinned === pinned)) {
      seen.add(tab.id);
      const row = tabRow(tab, animate);
      const group = members.get(tab.group);
      row.classList.toggle("in-tab-group", !!group);
      if (!drag) row.hidden = !!group && collapsed.has(tab.group);
      (group || ordered).push(row);
    }
    for (const [name, rows] of members) {
      // Keep an empty group in Today so it can be reused, renamed or removed.
      if (!rows.length && (pinned || pinnedGroups.has(name))) continue;
      const key = JSON.stringify([state.space, pinned, name]);
      seenGroups.add(key);
      let header = groupEls.get(key);
      if (!header) {
        header = createGroupHeader(name);
        groupEls.set(key, header);
      }
      const folded = collapsed.has(name);
      const toggle = header.querySelector(".tab-group-toggle");
      const count = counts.get(name);
      toggle.setAttribute("aria-expanded", String(!folded));
      toggle.setAttribute("aria-description", tabCount(count));
      setText(toggle.querySelector(".tab-group-count"), String(count));
      setTitle(toggle, `${folded ? "Expand" : "Collapse"} ${name}`);
      header.toggleAttribute("data-active", folded && rows.some((row) => Number(row.dataset.id) === state.active));
      ordered.push(header, ...rows);
    }
  }
  for (const tab of state.agent?.tabs || []) seen.add(tab.id);

  // Keep DOM order in sync with the host's order (skip while dragging).
  if (drag) {
    drag.needsRender = true;
  } else {
    ordered.forEach((el, index) => {
      if (tabsEl.children[index] !== el) tabsEl.insertBefore(el, tabsEl.children[index] || null);
    });
    for (const [key, header] of groupEls) {
      if (!seenGroups.has(key)) {
        header.remove();
        groupEls.delete(key);
      }
    }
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

function createGroupHeader(name) {
  const header = document.createElement("div");
  header.className = "tab-group-header";
  header.dataset.tabGroup = name;
  const toggle = document.createElement("button");
  toggle.type = "button";
  toggle.className = "tab-group-toggle";
  toggle.setAttribute("aria-label", `Tab group: ${name}`);
  const label = document.createElement("span");
  label.className = "tab-group-name";
  label.textContent = name;
  const count = document.createElement("span");
  count.className = "tab-group-count";
  count.setAttribute("aria-hidden", "true");
  toggle.append(label, count);
  toggle.addEventListener("click", () => {
    send("setTabGroupCollapsed", { space: state.space, group: name, collapsed: toggle.getAttribute("aria-expanded") === "true" });
  });
  const more = document.createElement("button");
  more.type = "button";
  more.className = "tab-group-menu";
  more.setAttribute("aria-haspopup", "menu");
  more.setAttribute("aria-expanded", "false");
  more.setAttribute("aria-label", `Actions for ${name}`);
  more.innerHTML = ICONS.more;
  more.addEventListener("click", () => {
    if (closedByOwner !== more) openGroupMenu(name, more);
  });
  header.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    openGroupMenu(name, more);
  });
  header.append(toggle, more);
  return header;
}

/** Whether the Agent group of a space is folded (remembered in this browser only). */
const AGENT_FOLD = "agentGroupFolded:";
function agentFolded(space) {
  try {
    return localStorage.getItem(AGENT_FOLD + space) === "1";
  } catch {
    return false;
  }
}
function setAgentFolded(space, on) {
  try {
    if (on) localStorage.setItem(AGENT_FOLD + space, "1");
    else localStorage.removeItem(AGENT_FOLD + space);
  } catch {}
}

/** Tabs background tasks opened in this space, under "Agent · N working" (spec 08). They're
 *  muted, and close a while after their task ends unless the user keeps one. */
function renderAgentGroup() {
  const group = state.agent || { tabs: [], working: 0 };
  agentGroup.hidden = !group.tabs.length;
  const folded = agentFolded(state.space);
  agentGroup.classList.toggle("folded", folded);
  agentToggle.setAttribute("aria-expanded", String(!folded));
  setText($("#agent-label"), group.working ? `Agent · ${group.working} working` : "Agent");
  const mute = group.canMute === false ? " This computer can't mute them." : " They start muted.";
  setTitle(agentToggle, `Tabs the agent opened for tasks running in the background.${mute} They close 15 minutes after their task ends; Keep this tab moves one to Today.`);
  const animate = renderedSpace !== null;
  group.tabs.forEach((tab, index) => {
    const el = tabRow(tab, animate);
    el.hidden = false;
    el.classList.add("agent-tab");
    if (agentTabsEl.children[index] !== el) agentTabsEl.insertBefore(el, agentTabsEl.children[index] || null);
  });
}

agentToggle.addEventListener("click", () => {
  setAgentFolded(state.space, !agentFolded(state.space));
  renderAgentGroup();
});

/** Bring a tab's row up to date with the host's state. */
function updateTab(el, tab, isNew) {
  el.classList.toggle("agent-tab", !!tab.task);
  const title = tabTitle(tab);
  setText(el.querySelector(".tab-title"), title);
  const color = tab.color || "";
  el.toggleAttribute("data-colored", !!color);
  if (el.style.getPropertyValue("--tab-color") !== color) el.style.setProperty("--tab-color", color);
  // Its profile (16): the initial on the favicon, the name in the tooltip.
  const profile = tab.profile || null;
  const badge = el.querySelector(".tab-profile");
  badge.hidden = !profile;
  setText(badge, profile ? profile.initial : "");
  if (badge.style.getPropertyValue("--profile") !== (profile?.color || "")) badge.style.setProperty("--profile", profile?.color || "");
  const named = profile ? `${profile.name} · ${title}` : title;
  setTitle(el, tab.suspended ? `${named}\n(Asleep to save memory)` : named);
  const active = tab.id === state.active;
  el.classList.toggle("active", active);
  el.classList.toggle("split-partner", !active && !!state.splitShown && !!tab.split && userTabs.has(tab.id));
  el.classList.toggle("in-split", !!tab.split);
  el.classList.toggle("loading", !!tab.loading && !tab.newTab);
  el.classList.toggle("suspended", !!tab.suspended);
  el.classList.toggle("aging", !!tab.aging);
  el.classList.toggle("pinned", !!tab.pinned);
  el.classList.toggle("unloaded", !!tab.unloaded);
  el.classList.toggle("away", !!tab.awayFromPin && !tab.unloaded);
  el.classList.toggle("audible", !!tab.audible);
  el.classList.toggle("muted", !!tab.muted);
  el.classList.toggle("blank", !!tab.newTab);
  renderAgent(el, tab.agent, !isNew);
  setTitle(el.querySelector(".tab-audio"), tab.muted ? "Unmute tab" : "Mute tab");
  const pin = el.querySelector(".tab-pin");
  setTitle(pin, tab.pinned ? "Unpin tab" : "Pin tab");
  pin.setAttribute("aria-label", pin.title);
  setTitle(el.querySelector(".tab-close"), keys(tab.pinned ? "Unload tab (Ctrl+W)" : "Close tab (Ctrl+W)"));
  el.setAttribute("aria-selected", active);

  const img = el.querySelector(".favicon");
  const favicon = tab.favicon || "";
  if (img.dataset.src !== favicon) {
    img.dataset.src = favicon;
    img.classList.toggle("missing", !favicon);
    if (favicon) img.src = favicon;
    else img.removeAttribute("src");
  }
}

/** agent: null or {state: "run" | "needs", step}. `existing`: the row was already on screen. */
function renderAgent(el, agent, existing) {
  const on = !!agent;
  const needs = on && agent.state === "needs";
  const paused = on && agent.state === "paused";
  const was = el.classList.contains("agent");
  el.classList.toggle("agent", on);
  el.classList.toggle("needs", needs);
  el.classList.toggle("paused", paused);
  if (on) {
    setText(el.querySelector(".tab-sub-text"), needs ? "Agent needs your OK" : paused ? "Agent paused" : `Agent · ${agent.step || "working"}`);
    // The row opens up once, when the agent starts in a tab already on screen.
    if (!was && existing) {
      el.classList.add("grow-in");
      el.addEventListener("animationend", (e) => e.target === el && el.classList.remove("grow-in"));
    }
  } else {
    el.classList.remove("grow-in");
  }
}

function createTabElement(id) {
  const el = template.content.firstElementChild.cloneNode(true);
  el.dataset.id = id;
  const img = el.querySelector(".favicon");
  img.addEventListener("error", () => img.classList.add("missing"));
  img.addEventListener("load", () => img.classList.remove("missing"));
  const on = (sel, fn) => el.querySelector(sel).addEventListener("click", (e) => {
    e.stopPropagation();
    fn(e);
  });

  on(".tab-audio", () => send("toggleMute", { id }));
  on(".tab-home", () => send("resetPin", { id }));
  on(".tab-close", () => send("closeTab", { id }));
  on(".tab-pin", () => send(el.classList.contains("pinned") ? "unpin" : "pin", { id }));
  on(".tab-unsplit", () => send("separate"));
  const more = el.querySelector(".tab-more");
  on(".tab-more", () => {
    if (closedByOwner === more) {
      closedByOwner = null;
      return;
    }
    const tab = findTab(id);
    if (tab) openTabMenu(tab, null, null, more);
  });
  el.addEventListener("auxclick", (e) => {
    if (e.button === 1) send("closeTab", { id }); // middle click
  });
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target.closest(".tab-close, .tab-audio, .tab-home, .tab-pin, .tab-unsplit, .tab-more")) return;
    send("activate", { id });
    // Agent tabs aren't dragged into place: Keep this tab moves one to Today.
    if (!el.classList.contains("agent-tab")) startDrag(e, el, id);
  });
  el.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const tab = findTab(id);
    if (tab) openTabMenu(tab, e.clientX, e.clientY);
  });
  return el;
}

// ------------------------------------------------------------------ tab dragging

function startDrag(e, el, id) {
  drag = { el, id, startY: e.clientY, moved: false, pinned: el.classList.contains("pinned") };
  el.setPointerCapture?.(e.pointerId);
  el.addEventListener("pointermove", onDragMove);
  el.addEventListener("pointerup", endDrag, { once: true });
  el.addEventListener("pointercancel", endDrag, { once: true });
}

function onDragMove(e) {
  if (!drag) return;
  const dy = e.clientY - drag.startY;
  if (!drag.moved && Math.abs(dy) < 5) return;
  if (!drag.moved) {
    drag.moved = true;
    drag.el.classList.add("dragging");
    // A today tab can be pinned by dropping it up there: say so.
    document.body.classList.toggle("dragging-today", !drag.pinned);
    closeMenu();
  }

  // Swap with a neighbour (a tab, or the today line) once the pointer passes its midpoint.
  const siblings = [...tabsEl.children].filter((row) => !row.hidden);
  const index = siblings.indexOf(drag.el);
  const next = siblings[index + 1];
  const prev = siblings[index - 1];
  const before = drag.el.offsetTop;
  if (next && e.clientY > next.getBoundingClientRect().top + next.offsetHeight / 2) {
    tabsEl.insertBefore(next, drag.el);
  } else if (prev && e.clientY < prev.getBoundingClientRect().top + prev.offsetHeight / 2) {
    tabsEl.insertBefore(drag.el, prev);
  }
  // However tall the rows are (an agent row is taller), follow the row's new place.
  drag.startY += drag.el.offsetTop - before;
  drag.el.style.transform = `translateY(${e.clientY - drag.startY}px)`;
  const children = [...tabsEl.children];
  document.body.classList.toggle("over-pinned", children.indexOf(drag.el) < children.indexOf(todayEl));
}

function endDrag() {
  if (!drag) return;
  const { el, id, moved, needsRender } = drag;
  el.removeEventListener("pointermove", onDragMove);
  el.classList.remove("dragging");
  el.style.transform = "";
  document.body.classList.remove("dragging-today", "over-pinned");
  drag = null;
  if (!moved) {
    if (needsRender) renderTabs();
    return;
  }
  // Above the today line is pinned; positions count within each section.
  const children = [...tabsEl.children];
  const index = children.indexOf(el);
  const line = children.indexOf(todayEl);
  const pinned = index < line;
  if (!state.tabGroups?.length) {
    send("moveTab", { id, to: pinned ? index : index - line - 1, pinned });
    return;
  }
  const before = children.slice(pinned ? 0 : line + 1, index);
  const header = before.findLastIndex((row) => row.classList.contains("tab-group-header"));
  const group = before[header]?.dataset.tabGroup ?? null;
  const to = before.slice(header + 1).filter((row) => row.classList.contains("tab")).length;
  send("moveTab", { id, to, pinned, group });
}

// ------------------------------------------------------------------ menus

/**
 * Show a menu. Items: {label, run, icon?, hint?, disabled?, danger?, color?, checked?}, "-" for
 * a line, {heading} for a small label, {swatches: [colors], selected, pick(color)}, or
 * {field: {value, placeholder, submit(text) -> error or ""}} for a name typed in place (Enter
 * submits; an error keeps the menu open and says why).
 * `at`: {x, y} (a right click), or {below: element} to sit under it across the sidebar.
 * `owner` is the button that opened it, if any (marked expanded while it's open; clicking it
 * again closes the menu).
 */
function openMenu(at, items, owner = null) {
  menu.replaceChildren(
    ...items.map((item) => {
      if (item === "-") {
        const sep = document.createElement("div");
        sep.className = "menu-sep";
        return sep;
      }
      if (item.heading) {
        const heading = document.createElement("div");
        heading.className = "menu-heading";
        heading.textContent = item.heading;
        return heading;
      }
      if (item.field) {
        const wrap = document.createElement("div");
        wrap.className = "menu-field";
        const input = document.createElement("input");
        input.className = "menu-input";
        input.value = item.field.value || "";
        input.placeholder = item.field.placeholder || "";
        input.maxLength = 40;
        input.spellcheck = false;
        const error = document.createElement("div");
        error.className = "menu-error";
        input.addEventListener("keydown", (e) => {
          if (e.key !== "Enter") return;
          e.preventDefault();
          const problem = item.field.submit(input.value);
          if (problem) error.textContent = problem;
          else closeMenu();
        });
        input.addEventListener("input", () => (error.textContent = ""));
        wrap.append(input, error);
        return wrap;
      }
      if (item.swatches) {
        const row = document.createElement("div");
        row.className = "menu-swatches";
        for (const color of item.swatches) {
          const swatch = document.createElement("button");
          swatch.className = "swatch" + (color === item.selected ? " selected" : "");
          swatch.style.setProperty("--color", color);
          swatch.setAttribute("aria-label", `Colour ${color}`);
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
        const square = document.createElement("i");
        square.style.setProperty("--color", item.color);
        dot.append(square);
        button.append(dot);
      } else if (item.icon) {
        button.insertAdjacentHTML("beforeend", item.icon);
      } else if (item.icon !== false) {
        const space = document.createElement("span");
        space.className = "menu-icon-space";
        button.append(space);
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
  menu.style.width = "";
  menu.hidden = false;
  menuOwner = owner;
  owner?.setAttribute("aria-expanded", "true");
  // Keep it inside the sidebar.
  let x = at.x, y = at.y;
  if (at.below) {
    // Across the sidebar, under the row (above it if there's no room).
    menu.style.width = `${innerWidth - 20}px`;
    const r = at.below.getBoundingClientRect();
    const h = menu.getBoundingClientRect().height;
    x = 10;
    y = r.bottom + 4 + h <= innerHeight - 6 ? r.bottom + 4 : r.top - 4 - h;
  }
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(6, Math.min(x, innerWidth - r.width - 6))}px`;
  menu.style.top = `${Math.max(6, Math.min(y, innerHeight - r.height - 6))}px`;
  const field = menu.querySelector(".menu-input");
  if (field) {
    field.focus();
    field.select();
  }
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

function copyLink(url) {
  navigator.clipboard?.writeText(url).catch(() => {});
}

/** The tab's menu, from its ⋯ (`owner`, the menu sits under the row) or a right click at (x, y). */
function openTabMenu(tab, x, y, owner = null) {
  if (tab.task) return openAgentTabMenu(tab, x, y, owner);
  const items = [];
  if (tab.split) items.push({ label: "Separate split view", icon: ICONS.unsplit, hint: shortcut("Ctrl+\\"), run: () => send("separate") });
  else if (tab.id !== state.active) items.push({ label: "Split view", icon: ICONS.split, run: () => send("splitWith", { id: tab.id }) });
  else items.push({ label: "Split view", icon: ICONS.split, hint: shortcut("Ctrl+\\"), run: () => send("toggleSplit") });
  items.push(tab.pinned
    ? { label: "Unpin tab", icon: ICONS.unpin, run: () => send("unpin", { id: tab.id }) }
    : { label: "Pin tab", icon: ICONS.pin, run: () => send("pin", { id: tab.id }), disabled: tab.newTab });
  if (tab.pinned && tab.awayFromPin && !tab.unloaded) {
    items.push({ label: "Back to the pinned page", icon: ICONS.home, run: () => send("resetPin", { id: tab.id }) });
    items.push({ label: "Pin this page instead", icon: ICONS.here, run: () => send("setPinHere", { id: tab.id }) });
  }
  if (tab.url && !tab.newTab) items.push({ label: "Copy link", icon: ICONS.copy, hint: shortcut("Ctrl+Shift+C"), run: () => copyLink(tab.url) });
  if (tab.audible || tab.muted) items.push({ label: tab.muted ? "Unmute tab" : "Mute tab", icon: ICONS.sound, run: () => send("toggleMute", { id: tab.id }) });
  items.push({ label: "Ask the agent", icon: ICONS.agent, hint: shortcut("Ctrl+J"), run: () => send("askAboutTab", { id: tab.id }) });
  // A web page's site: what the agent may do there (the host says which level applies now).
  if (tab.agentSite != null) items.push({ label: "Agent on this site", icon: ICONS.shield, run: () => openSiteMenu(tab, x, y, owner) });
  items.push({ label: "Tab group", icon: ICONS.folder, hint: tab.group || "", run: () => openTabGroupPicker(tab, x, y, owner) });
  items.push(tabColorItem(tab, x, y, owner));
  // Profiles (16): not while a task works in it (its page would load again under it).
  if (profilesOn()) items.push({ label: "Open in profile", icon: ICONS.profile, disabled: !!tab.agent, run: () => openTabProfileMenu(tab, x, y, owner) });
  const others = state.spaces.map((s, i) => [s, i]).filter(([s]) => s.id !== state.space);
  if (others.length) {
    items.push("-", { heading: "Move to space" });
    for (const [space, i] of others) {
      items.push({ label: space.name, color: space.color, hint: i < 9 ? shortcut(`Alt+${i + 1}`) : "", run: () => send("moveToSpace", { id: tab.id, space: space.id }) });
    }
  }
  items.push("-");
  if (tab.pinned) {
    if (!tab.unloaded) items.push({ label: "Unload tab", icon: ICONS.moon, hint: shortcut("Ctrl+W"), run: () => send("closeTab", { id: tab.id }) });
    items.push({ label: "Remove pinned tab", icon: ICONS.x, danger: true, run: () => {
      send("unpin", { id: tab.id });
      send("closeTab", { id: tab.id });
    } });
  } else {
    items.push({ label: "Close tab", icon: ICONS.x, danger: true, hint: shortcut("Ctrl+W"), run: () => send("closeTab", { id: tab.id }) });
  }
  openMenu(owner ? { below: owner.closest(".tab") } : { x, y }, items, owner);
}

function groupNameMenu(at, owner, group, done) {
  openMenu(at, [{ heading: group ? "Rename group" : "New group" }, { field: {
    value: group,
    placeholder: "Group name",
    submit: (value) => {
      const name = value.trim();
      if (!name || name.toLowerCase() === "no groups") return "Enter a group name other than No groups.";
      if ((state.tabGroups || []).some((g) => g !== group && g.toLowerCase() === name.toLowerCase())) return "A group already has that name.";
      done(name);
      return "";
    },
  } }], owner);
}

function openTabGroupPicker(tab, x, y, owner) {
  const at = owner ? { below: owner.closest(".tab") } : { x, y };
  const space = state.space;
  const move = (group) => send("setTabGroup", { id: tab.id, space, group });
  const current = tab.group ?? null;
  const groups = state.tabGroups || [];
  openMenu(at, [
    { heading: "Tab group" },
    { label: "No groups", checked: current === null, run: () => move(null) },
    ...groups.map((name) => ({ label: name, checked: current === name, run: () => move(name) })),
    "-",
    { label: "New group…", icon: ICONS.plus, run: () => groupNameMenu(at, owner, null, (name) => send("createTabGroup", { id: tab.id, space, name })) },
  ], owner);
}

function openGroupMenu(group, owner) {
  const at = { below: owner.closest(".tab-group-header") };
  const space = state.space;
  openMenu(at, [
    { heading: group },
    { label: "Rename group…", icon: ICONS.rename, run: () => groupNameMenu(at, owner, group, (name) => send("renameTabGroup", { space, group, name })) },
    { label: "Ungroup tabs", icon: ICONS.x, run: () => send("deleteTabGroup", { space, group }) },
  ], owner);
}

function tabColorItem(tab, x, y, owner) {
  return { label: "Tab color", icon: ICONS.color, run: () => {
    const at = owner ? { below: owner.closest(".tab") } : { x, y };
    const pick = (color) => send("tabColor", { id: tab.id, color });
    openMenu(at, [
      { heading: "Tab color" },
      { swatches: SPACE_COLORS, selected: tab.color, pick },
      { label: "Default color", checked: !tab.color, run: () => pick(null) },
    ], owner);
  } };
}

/** An agent tab's menu: keep it among today's tabs, stop its task, or close it. */
function openAgentTabMenu(tab, x, y, owner) {
  const items = [{ label: "Keep this tab", icon: ICONS.here, run: () => send("keepTab", { id: tab.id }) }];
  if (tab.agent) items.push({ label: "Stop task", icon: ICONS.stop, run: () => send("stopTask", { task: tab.task }) });
  if (tab.url && !tab.newTab) items.push({ label: "Copy link", icon: ICONS.copy, hint: shortcut("Ctrl+Shift+C"), run: () => copyLink(tab.url) });
  items.push(tabColorItem(tab, x, y, owner));
  items.push("-", { label: "Close tab", icon: ICONS.x, danger: true, hint: shortcut("Ctrl+W"), run: () => send("closeTab", { id: tab.id }) });
  openMenu(owner ? { below: owner.closest(".tab") } : { x, y }, items, owner);
}

const SITE_LEVELS = [["ask", "Ask first"], ["act", "Can act"], ["read", "Read only"], ["blocked", "No access"]];

/** The tab menu's "Agent on this site": the levels, in the same place as the tab menu was. */
function openSiteMenu(tab, x, y, owner) {
  let host = "";
  try {
    host = new URL(tab.url).hostname.replace(/^www\./, "");
  } catch {}
  const items = [{ heading: `Agent on ${host}` }];
  for (const [level, label] of SITE_LEVELS) {
    items.push({ label, checked: tab.agentSite === level, run: () => send("agentSite", { id: tab.id, level: level === "ask" ? null : level }) });
  }
  openMenu(owner ? { below: owner.closest(".tab") } : { x, y }, items, owner);
}

// ------------------------------------------------------------------ profiles (spec 16)

/** Profiles work here (macOS 14+, a WebView2 runtime with profiles) and the host has them. */
const profilesOn = () => !!state.profileSupport?.on;
const savedProfiles = () => (state.profiles || []).filter((p) => !p.temporary);
const tabCount = (n) => `${n} ${n === 1 ? "tab" : "tabs"}`;

/** Why `name` can't name a profile ("" if it can): empty, a word the agent uses itself
 *  ("main", "new temporary", "Temporary 2"), or another profile's name (case aside). */
function profileNameProblem(name, except = null) {
  const n = name.trim();
  if (!n) return "Give the profile a name.";
  if (/^(main|new temporary|temporary( \d+)?)$/i.test(n)) return `“${n}” is kept for the agent; pick another name.`;
  if ((state.profiles || []).some((p) => p.id !== except && p.name.trim().toLowerCase() === n.toLowerCase())) return `There's already a profile named “${n}”.`;
  return "";
}

/** A menu that asks for a profile's name; `done(name)` once it's a good one. */
function openNameMenu(at, owner, heading, value, except, done) {
  openMenu(at, [{ heading }, { field: { value, placeholder: "Profile name", submit: (text) => {
    const problem = profileNameProblem(text, except);
    if (!problem) done(text.trim());
    return problem;
  } } }], owner);
}

/** The tab menu's "Open in profile": Main, every profile it can go to, New profile…, Temporary.
 *  The page loads again there, with that profile's sign-ins. */
function openTabProfileMenu(tab, x, y, owner) {
  const at = owner ? { below: owner.closest(".tab") } : { x, y };
  const here = tab.profile?.id ?? null;
  const move = (profile) => send("openInProfile", { id: tab.id, profile });
  const items = [{ heading: "Open in profile" }, { label: "Main", icon: ICONS.profile, checked: here === null, run: () => here !== null && move("main") }];
  for (const p of state.profiles || []) {
    // On a Mac a temporary profile holds one tab.
    if (p.temporary && p.id !== here && !state.profileSupport?.sharedTemporary && p.tabs > 0) continue;
    items.push({ label: p.name, color: p.color, checked: p.id === here, run: () => p.id !== here && move(p.id) });
  }
  items.push("-",
    { label: "New profile…", icon: ICONS.plus, run: () => openNameMenu(at, owner, "New profile", "", null, (name) => send("newProfile", { name, id: tab.id })) },
    { label: "Temporary", icon: ICONS.moon, hint: "signed out", run: () => move("temporary") });
  openMenu(at, items, owner);
}

/** "Profile for new tabs" in a space's menus: Main or a saved profile. */
function spaceProfileItem(space, at, owner = null) {
  const current = savedProfiles().find((p) => p.id === space.profile);
  return { label: "Profile for new tabs", icon: ICONS.profile, hint: current ? current.name : "Main", run: () => openSpaceProfileMenu(space, at, owner) };
}

function openSpaceProfileMenu(space, at, owner) {
  const pick = (profile) => send("spaceProfile", { space: space.id, profile });
  const current = space.profile ?? null;
  const items = [{ heading: `Profile for new tabs in ${space.name}` }, { label: "Main", icon: ICONS.profile, checked: current === null, run: () => pick(null) }];
  for (const p of savedProfiles()) items.push({ label: p.name, color: p.color, checked: p.id === current, run: () => pick(p.id) });
  openMenu(at, items, owner);
}

/** Profiles…: the saved ones (each opens its own menu) and New profile…. */
function openProfilesMenu(at, owner) {
  const items = [{ heading: "Profiles" }];
  for (const p of savedProfiles()) items.push({ label: p.name, color: p.color, hint: tabCount(p.tabs || 0), run: () => openProfileMenu(p, at, owner) });
  items.push("-", { label: "New profile…", icon: ICONS.plus, run: () => openNameMenu(at, owner, "New profile", "", null, (name) => send("newProfile", { name })) });
  openMenu(at, items, owner);
}

/** One profile: rename, colour, Sign out of everything, Delete (both ask first). */
function openProfileMenu(p, at, owner) {
  const n = p.tabs || 0;
  openMenu(at, [
    { heading: p.name },
    { label: "Rename profile", icon: ICONS.rename, run: () => openNameMenu(at, owner, "Rename profile", p.name, p.id, (name) => name !== p.name && send("renameProfile", { profile: p.id, name })) },
    { heading: "Colour" },
    { swatches: SPACE_COLORS, selected: p.color, pick: (color) => send("profileColor", { profile: p.id, color }) },
    "-",
    { label: "Sign out of everything", icon: ICONS.signOut, run: () => {
      if (confirm(`Sign out of everything in the profile “${p.name}”? Its sites forget its cookies and saved data, so it's signed out everywhere.`)) send("clearProfile", { profile: p.id });
    } },
    { label: "Delete profile", icon: ICONS.trash, danger: true, run: () => {
      const tabs = n ? ` Its ${tabCount(n)} ${n === 1 ? "closes" : "close"} and` : "";
      if (confirm(`Delete the profile “${p.name}”?${tabs} its sign-ins and site data are removed.`)) send("deleteProfile", { profile: p.id });
    } },
  ], owner);
}

let noticeTimer = 0;
/** Something the host refused, for a few seconds. */
function showNotice(text) {
  const el = $("#notice");
  el.textContent = text || "";
  el.hidden = !text;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (el.hidden = true), 4000);
}

function renameSpace(space) {
  if (space.id !== state.space) send("switchSpace", { space: space.id });
  renameNewSpace = space.id !== state.space;
  if (space.id === state.space) startRename();
}

function deleteSpace(space) {
  // Nothing is lost (its tabs go to the archive), but it's a big change.
  if (confirm(`Delete the space "${space.name}"? Its tabs move to the archive.`)) send("deleteSpace", { space: space.id });
}

/** One space's menu (a space button's right click): rename, colour, new, delete. */
function openSpaceMenu(space, x, y) {
  openMenu({ x, y }, [
    { label: "Rename space", icon: ICONS.rename, run: () => renameSpace(space) },
    { heading: "Colour" },
    { swatches: SPACE_COLORS, selected: space.color, pick: (color) => send("spaceColor", { space: space.id, color }) },
    "-",
    ...(profilesOn() ? [spaceProfileItem(space, { x, y }), "-"] : []),
    { label: "New space", icon: ICONS.plus, run: newSpace },
    { label: "Delete space", icon: ICONS.trash, danger: true, disabled: state.spaces.length < 2, run: () => deleteSpace(space) },
  ]);
}

/** The space selector's menu: every space (the current one checked, with its Alt+N), then
    the current space's colour, rename, new and delete. */
function openSpaceSelector() {
  const space = currentSpace();
  const r = spaceSelector.getBoundingClientRect();
  const items = state.spaces.map((s, i) => ({
    label: s.name,
    color: s.color,
    checked: s.id === state.space,
    hint: i < 9 ? shortcut(`Alt+${i + 1}`) : "",
    run: () => s.id !== state.space && send("switchSpace", { space: s.id }),
  }));
  if (space) {
    items.push("-", { heading: "Colour" },
      { swatches: SPACE_COLORS, selected: space.color, pick: (color) => send("spaceColor", { space: space.id, color }) });
  }
  items.push("-", { label: "Rename space", icon: ICONS.rename, run: startRename }, { label: "New space", icon: ICONS.plus, run: newSpace });
  if (space) items.push({ label: "Delete space", icon: ICONS.trash, danger: true, disabled: state.spaces.length < 2, run: () => deleteSpace(space) });
  // Profiles (16): this space's default, and managing them.
  const at = { x: r.left, y: r.bottom + 4 };
  if (space && profilesOn()) items.push("-", spaceProfileItem(space, at, spaceSelector), { label: "Profiles…", icon: ICONS.profile, run: () => openProfilesMenu(at, spaceSelector) });
  items.push("-", { label: "Settings…", hint: shortcut("Ctrl+,"), run: () => send("openBrowserSettings") });
  if (state.update) items.push({ label: "Updates…", icon: updateIcons.ready, run: () => openUpdates() });
  openMenu(at, items, spaceSelector);
  // Centred under the selector (openMenu keeps it inside the sidebar).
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
  openSpaceSelector();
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
    spaceDot.textContent = initial(name);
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

sidebarToggle.addEventListener("click", () => send("toggleSidebar"));
$("#search").addEventListener("click", () => send("search"));
$("#new-tab").addEventListener("click", () => send("newTab"));
$("#list-fill").addEventListener("dblclick", () => send("newTab"));
$("#clear-today").addEventListener("click", () => send("clearToday"));
archiveBtn.addEventListener("click", () => send("openArchive"));
$("#open-library").addEventListener("click", () => send("openLibrary"));
$("#new-space").addEventListener("click", newSpace);

// Empty space in the top row starts a native window drag or toggles maximization.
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
    for (const el of root.querySelectorAll("kbd")) el.textContent = keys(el.textContent).replace(/^Ctrl$/, "⌘");
  }
}

send("ready");
