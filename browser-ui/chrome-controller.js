import { flushSync, mount, unmount } from "svelte";
import TabRow from "./TabRow.svelte";
import TabGroupHeader from "./TabGroupHeader.svelte";
import { createMenu } from "./menu.js";

export default function initialize(updates, agentGroupView) {
  // The Rust host owns the sidebar state. It sends {type:"state"} snapshots and
  // {type:"tabMetadata", space, tabs} patches keyed by tab ID. User actions are sent back
  // as {cmd: ...} messages. The page cards'
  // toolbars (back, forward, reload, the omnibox, Split, Agent, the window buttons) are
  // Toolbar.svelte.
  // Renders only touch what changed, so the sidebar never re-lays out for nothing.

  const host = window.chrome.webview;
  const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

  const $ = (sel) => document.querySelector(sel);
  const sidebar = $("#sidebar");
  const tabList = $("#tab-list");
  const spaceTrack = $("#space-track");
  const spacePreview = $("#space-preview");
  const tabsEl = $("#tabs");
  const tabActions = $("#tab-actions");
  const pinnedLabel = $("#pinned-label");
  const topbar = $("#topbar");
  const spaceSelector = $("#space-selector");
  const spaceName = $("#space-name");
  const spaceRename = $("#space-rename");
  const archiveBtn = $("#archive");
  const archiveLabel = $("#archive-label");
  const archiveCount = $("#archive-count");
  const agentTabsEl = $("#agent-tabs");
  const agentToggle = $("#agent-toggle");
  const menu = $("#menu");
  // On macOS the shortcuts use ⌘ (⌃ for spaces), and the window has its own traffic lights
  // at the top left (body.mac makes room for them). Hints are written the Windows way and translated here.
  const MAC = /^Mac/.test(navigator.platform);
  const MAC_KEYS = [[/Alt\+Left/g, "⌘["], [/Alt\+Right/g, "⌘]"], [/Alt\+/g, "⌃"], [/Shift\+/g, "⇧"], [/Ctrl[+ ]/g, "⌘"], [/\bF5\b/g, "⌘R"]];
  const keys = (hint) => (MAC ? MAC_KEYS.reduce((text, [from, to]) => text.replace(from, to), hint) : hint);
  /** A shortcut as shown in a menu: "Ctrl+Shift+C" reads "Ctrl Shift C" (⌘⇧C on macOS). */
  const shortcut = (hint) => keys(hint).replace(/\+(?=.)/g, " ");

  const ICONS = {
    update: '<svg viewBox="0 0 16 16"><path d="M13 7a5 5 0 1 0-.7 4.5M13 3v4H9"/></svg>',
    splitLeft: '<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10M4.75 6v4"/></svg>',
    splitRight: '<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10M11.25 6v4"/></svg>',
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
  let renderedActive = null;
  let renameNewSpace = false; // the "+" button was clicked: rename the space it makes
  let lastFlash = 0; // the archivedFlash last seen
  let flashTimer = 0;

  host.addEventListener("message", (event) => {
    const msg = event.data;
    if (msg.type === "dialogClosed") {
      spaceSelector.focus();
      return;
    }
    if (msg.type === "sidebarWidth") {
      document.documentElement.style.setProperty("--sidebar-width", `${msg.fraction * 100}vw`);
      return;
    }
    if (msg.type === "tabGroupError" || msg.type === "profileError") showNotice(msg.text);
    if (msg.type === "spaceSwipeRejected") {
      resetWheel();
      clearSpaceSwipe();
      return;
    }
    if (msg.type === "state") {
      const changedSpace = msg.space !== state.space;
      if (changedSpace) {
        if (!menu.hidden) closeMenu();
        endRename(false);
      }
      state = msg;
      userTabs = new Map(state.tabs.map((tab) => [tab.id, tab]));
      if (drag && (changedSpace || state.sidebar === "hidden" || !userTabs.has(drag.id))) clearDrag();
      const swipe = spaceSwipe;
      const arriving = swipe?.waiting && swipe.neighbor.id === state.space;
      if (arriving && swipe.animation && state.sidebar !== "hidden") return;
      const destinationRemoved = swipe?.waiting && !state.spaces.some((space) => space.id === swipe.neighbor.id);
      if ((changedSpace && !arriving) || destinationRemoved) clearSpaceSwipe();
      renderState();
    } else if (msg.type === "tabMetadata" && msg.space === state.space) {
      // The order and groups stayed the same. Preserve the rows, including any drag in progress.
      for (const tab of msg.tabs) {
        const current = userTabs.get(tab.id);
        if (!current) continue;
        Object.assign(current, tab);
        const row = renderedSpace === state.space && tabEls.get(tab.id);
        if (row) updateTab(row, current, false);
      }
      flushSync();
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

  const setText = (el, text) => { if (el.textContent !== text) el.textContent = text; };
  const setTitle = (el, title) => { if (el.title !== title) el.title = title; };

  function renderState() {
    const changedSpace = state.space !== renderedSpace;
    if (changedSpace) tabList.scrollTop = 0;
    render();
    if (changedSpace && spaceSwipe?.waiting && spaceSwipe.neighbor.id === state.space) {
      tabList.scrollTop = spacePreview.scrollTop;
    }
    if (changedSpace || state.sidebar === "hidden") clearSpaceSwipe();
    if (renameNewSpace && changedSpace) {
      renameNewSpace = false;
      startRename();
    }
  }

  function updateTabSections(space, label, actions) {
    const unpinned = space.tabs.filter((tab) => !tab.pinned).length;
    label.hidden = unpinned === space.tabs.length;
    const archive = actions.querySelector(".archive-unpinned");
    archive.hidden = !unpinned;
    setText(archive.querySelector(".num"), String(unpinned));
    archive.setAttribute("aria-label", `Archive ${unpinned} unpinned ${unpinned === 1 ? "tab" : "tabs"}`);
  }

  function render() {
    document.body.classList.toggle("peek", state.sidebar === "peek");
    updateTabSections(state, pinnedLabel, tabActions);
    renderArchive();
    renderSpaces();
    const animateTabs = renderedSpace === state.space;
    renderTabs();
    renderAgentGroup(animateTabs);
    updates.render(state.update);
    flushSync();
    // Background updates, including opening the command bar, mustn't undo a
    // manual scroll or move the drop target under the pointer.
    const active = tabEls.get(state.active);
    if (active && !drag && (!animateTabs || active !== renderedActive)) {
      const target = active.hidden ? tabsEl.querySelector(".tab-group-header[data-active]") : active;
      target?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
    renderedActive = active;
  }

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
    document.documentElement.style.setProperty("--chrome-background", state.chromeColor || "");
    setSpaceSurface(document.documentElement, state.surfaceColor);
    setText(spaceName, space?.name || "");
    setTitle(spaceSelector, space ? `${space.name}: spaces` : "Spaces");
  }

  function setSpaceSurface(element, color) {
    element.style.setProperty("--space-surface", color || "");
    element.toggleAttribute("data-space-theme", !!color);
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

  function spaceRows(space, actions, makeRow, makeHeader) {
    const ordered = [];
    const groups = space.tabGroups || [];
    const collapsed = new Set(space.collapsedTabGroups || []);
    const counts = new Map(groups.map((name) => [name, 0]));
    for (const { group } of space.tabs) {
      if (counts.has(group)) counts.set(group, counts.get(group) + 1);
    }
    const pinnedGroups = new Set(space.tabs.filter((t) => t.pinned).map((t) => t.group));
    for (const pinned of [true, false]) {
      if (!pinned) ordered.push(actions);
      const members = new Map(groups.map((name) => [name, []]));
      for (const tab of space.tabs.filter((t) => !!t.pinned === pinned)) {
        const row = makeRow(tab);
        const group = members.get(tab.group);
        row.classList.toggle("in-tab-group", !!group);
        const hidden = !!group && collapsed.has(tab.group);
        if (!drag && row.hidden !== hidden) row.hidden = hidden;
        (group || ordered).push(row);
      }
      for (const [name, rows] of members) {
        // Keep an empty group in the regular tab list so it can be reused, renamed or removed.
        if (!rows.length && (pinned || pinnedGroups.has(name))) continue;
        const header = makeHeader(name, pinned);
        const folded = collapsed.has(name);
        flushSync(() => groupViews.get(header).update({
          folded,
          count: counts.get(name),
          active: folded && rows.some((row) => Number(row.dataset.id) === space.active),
        }));
        ordered.push(header, ...rows);
      }
    }
    return ordered;
  }

  function renderTabs() {
    const seen = new Set();
    const seenGroups = new Set();
    const animate = renderedSpace !== null && renderedSpace === state.space;
    const ordered = spaceRows(state, tabActions, (tab) => {
      seen.add(tab.id);
      return tabRow(tab, animate);
    }, (name, pinned) => {
      const key = JSON.stringify([state.space, pinned, name]);
      seenGroups.add(key);
      if (!groupEls.has(key)) groupEls.set(key, createGroupHeader(name));
      return groupEls.get(key);
    });
    for (const tab of state.agent?.tabs || []) seen.add(tab.id);

    // Remove stale nodes first. Reordering before removing a closed tab would
    // detach every following row, including the one holding keyboard focus.
    for (const [id, el] of tabEls) {
      if (!seen.has(id)) {
        removeTabRow(el);
        tabEls.delete(id);
      }
    }
    if (drag) {
      drag.needsRender = true;
    } else {
      for (const [key, header] of groupEls) {
        if (!seenGroups.has(key)) {
          unmount(groupViews.get(header));
          groupEls.delete(key);
        }
      }
      let cursor = tabsEl.firstElementChild;
      for (const el of ordered) {
        if (el !== cursor) tabsEl.insertBefore(el, cursor);
        else cursor = cursor.nextElementSibling;
      }
    }
    renderedSpace = state.space;
  }

  const groupViews = new WeakMap();
  function createGroupHeader(name) {
    const target = document.createDocumentFragment();
    const view = flushSync(() => mount(TabGroupHeader, { target, props: {
      name,
      collapse: (collapsed) => send("setTabGroupCollapsed", { space: state.space, group: name, collapsed }),
      menu: (button, context) => {
        if (context || closedByOwner !== button) openGroupMenu(name, button);
      },
    } }));
    const header = view.node();
    groupViews.set(header, view);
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
  function renderAgentGroup(animate = true) {
    const group = state.agent || { tabs: [], working: 0 };
    flushSync(() => agentGroupView.render(group, agentFolded(state.space)));
    group.tabs.forEach((tab, index) => {
      const el = tabRow(tab, animate);
      el.hidden = false;
      el.classList.add("agent-tab");
      if (agentTabsEl.children[index] !== el) agentTabsEl.insertBefore(el, agentTabsEl.children[index] || null);
    });
  }

  function toggleAgentGroup(folded) {
    setAgentFolded(state.space, folded);
    renderAgentGroup();
  }

  const tabViews = new WeakMap();

  function updateTab(el, tab, isNew, activeId = state.active) {
    const active = tab.id === activeId;
    const splitPartner = !active && !!state.splitShown && !!tab.split && userTabs.has(tab.id);
    const inactive = !active && !splitPartner && !tab.agent && (tab.suspended || tab.unloaded);
    const props = { ...tab, title: tabTitle(tab), active, splitPartner, inactive };
    tabViews.get(el).update(props, !isNew);
  }

  function createTabRowElement(id) {
    const target = document.createDocumentFragment();
    const view = flushSync(() => mount(TabRow, { target, props: { id, keys, send } }));
    const el = view.node();
    tabViews.set(el, view);
    return el;
  }

  function removeTabRow(el) {
    const view = tabViews.get(el);
    if (view) unmount(view);
  }

  function createTabElement(id) {
    const el = createTabRowElement(id);
    const on = (sel, fn) => el.querySelector(sel).addEventListener("click", (e) => {
      e.stopPropagation();
      fn(e);
    });

    on(".tab-home", () => send("resetPin", { id }));
    on(".tab-close", () => send("closeTab", { id }));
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
      if (e.button !== 0 || e.pointerType === "touch" || e.target.closest("button")) return;
      send("activate", { id });
      // Agent tabs aren't dragged into place: Keep this tab moves one to the regular tab list.
      if (!el.classList.contains("agent-tab")) startDrag(e, el, id);
    });
    el.addEventListener("pointerup", (e) => {
      if (e.isPrimary && e.pointerType === "touch" && !spaceSwipe?.axis && !e.target.closest("button")) send("activate", { id });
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
    if (drag) return;
    // Reordering a row detaches it from the DOM, which would drop its pointer capture.
    tabsEl.setPointerCapture(e.pointerId);
    drag = { el, id, pointerId: e.pointerId, startY: e.clientY, moved: false, pinned: el.classList.contains("pinned") };
  }

  function onDragMove(e) {
    if (drag?.pointerId !== e.pointerId) return;
    const dy = e.clientY - drag.startY;
    if (!drag.moved && Math.abs(dy) < 5) return;
    if (!drag.moved) {
      drag.moved = true;
      drag.el.classList.add("dragging");
      // Show where unpinned tabs can be dropped.
      document.body.classList.toggle("dragging-unpinned", !drag.pinned);
      closeMenu();
    }

    // A fast gesture can cross several rows between events. Find the last midpoint
    // crossed before moving the row, so we only have to lay it out once.
    const midpoint = (row) => row.getBoundingClientRect().top + row.offsetHeight / 2;
    let target;
    for (let row = drag.el.nextElementSibling; row; row = row.nextElementSibling) {
      if (row.hidden) continue;
      if (e.clientY <= midpoint(row)) break;
      target = row.nextSibling;
    }
    if (target === undefined) {
      for (let row = drag.el.previousElementSibling; row; row = row.previousElementSibling) {
        if (row.hidden) continue;
        if (e.clientY >= midpoint(row)) break;
        target = row;
      }
    }
    if (target !== undefined) {
      const before = drag.el.offsetTop;
      tabsEl.insertBefore(drag.el, target);
      drag.startY += drag.el.offsetTop - before;
    }
    drag.el.style.transform = `translateY(${e.clientY - drag.startY}px)`;
    document.body.classList.toggle("over-pinned", !!(drag.el.compareDocumentPosition(tabActions) & Node.DOCUMENT_POSITION_FOLLOWING));
  }

  function clearDrag() {
    const { el, pointerId } = drag;
    drag = null;
    if (tabsEl.hasPointerCapture(pointerId)) tabsEl.releasePointerCapture(pointerId);
    el.classList.remove("dragging");
    el.style.transform = "";
    document.body.classList.remove("dragging-unpinned", "over-pinned");
  }

  tabsEl.addEventListener("pointermove", onDragMove);
  tabsEl.addEventListener("pointerup", endDrag);
  tabsEl.addEventListener("pointercancel", endDrag);
  tabsEl.addEventListener("lostpointercapture", endDrag);
  function endDrag(e) {
    if (drag?.pointerId !== e.pointerId) return;
    const commit = e.type === "pointerup";
    if (commit) onDragMove(e);
    const { el, id, moved, needsRender } = drag;
    clearDrag();
    if (!commit || !moved) {
      if (moved || needsRender) renderTabs();
      return;
    }
    // Above the action row is pinned; positions count within each section.
    const children = [...tabsEl.children];
    const index = children.indexOf(el);
    const line = children.indexOf(tabActions);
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
    menu.hidden = false;
    menu.scrollTop = 0;
    scrollAtMenuOpen = tabList.scrollTop;
    const previous = menuOwner;
    if (previous !== owner) previous?.setAttribute("aria-expanded", "false");
    menuView.show(items, closeMenu);
    menu.style.width = "";
    menu.hidden = false;
    menu.scrollTop = 0;
    menuOwner = owner;
    owner?.setAttribute("aria-expanded", "true");
    // Keep it inside the sidebar.
    let x = at.x, y = at.y;
    if (at.below) menu.style.width = `${sidebar.clientWidth - 20}px`;
    const width = menu.offsetWidth;
    const height = menu.offsetHeight;
    if (at.below) {
      // Across the sidebar, under the row (above it if there's no room).
      const r = at.below.getBoundingClientRect();
      x = 10;
      y = r.bottom + 4 + height <= innerHeight - 6 ? r.bottom + 4 : r.top - 4 - height;
    }
    menu.style.left = `${Math.max(6, Math.min(x, sidebar.clientWidth - width - 6))}px`;
    menu.style.top = `${Math.max(6, Math.min(y, innerHeight - height - 6))}px`;
    const field = menu.querySelector(".menu-input");
    if (field) {
      field.focus();
      field.select();
    }
  }

  const menuView = createMenu(menu, "sidebar");
  let menuOwner = null;
  let scrollAtMenuOpen = 0;
  // The button whose press just closed its own menu: its click mustn't open it again.
  let closedByOwner = null;

  function closeMenu() {
    menu.hidden = true;
    menuView.clear();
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
  tabList.addEventListener("scroll", () => {
    if (!menu.hidden && tabList.scrollTop !== scrollAtMenuOpen) closeMenu();
  });

  function copyLink(url) {
    navigator.clipboard?.writeText(url).catch(() => {});
  }

  /** The tab's menu, from its ⋯ (`owner`, the menu sits under the row) or a right click at (x, y). */
  function openTabMenu(tab, x, y, owner = null) {
    if (tab.task) return openAgentTabMenu(tab, x, y, owner);
    const items = [];
    if (tab.split) items.push({ label: "Separate split view", icon: ICONS.unsplit, hint: shortcut("Ctrl+\\"), run: () => send("separate") });
    items.push(
      { label: "Split left", icon: ICONS.splitLeft, run: () => send("previewSplit", { id: tab.id, side: "left" }) },
      { label: "Split right", icon: ICONS.splitRight, run: () => send("previewSplit", { id: tab.id, side: "right" }) },
    );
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
        { swatches: state.colors || [], selected: tab.color, pick },
        { label: "Default color", checked: !tab.color, run: () => pick(null) },
      ], owner);
    } };
  }

  /** An agent tab's menu: keep it among the regular tabs, stop its task, or close it. */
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

  const tabCount = (n) => `${n} ${n === 1 ? "tab" : "tabs"}`;

  let noticeTimer = 0;
  /** Something the host refused, for a few seconds. */
  function showNotice(text) {
    const el = $("#notice");
    el.textContent = text || "";
    el.hidden = !text;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (el.hidden = true), 4000);
  }

  /** The space selector's menu: every space (the current one checked, with its Alt+N), then
      the current space's colour, rename and new. */
  function openSpaceSelector() {
    const space = currentSpace();
    const r = spaceSelector.getBoundingClientRect();
    const items = state.spaces.map((s, i) => ({
      label: s.name,
      color: s.color,
      checked: s.id === state.space,
      removeSpace: () => {
        const target = state.spaces.find((space) => space.id === s.id);
        if (target && state.spaces.length > 1) send("requestDeleteSpace", { space: target.id });
      },
      onlySpace: state.spaces.length < 2,
      trashIcon: ICONS.trash,
      hint: i < 9 ? shortcut(`Alt+${i + 1}`) : "",
      run: () => s.id !== state.space && send("switchSpace", { space: s.id }),
    }));
    if (space) {
      items.push("-", { heading: "Colour" },
        { swatches: state.colors || [], selected: space.color, pick: (color) => send("spaceColor", { space: space.id, color }) },
        { label: "Customize appearance…", run: () => send("openAppearance") });
    }
    items.push("-", { label: "Rename space", icon: ICONS.rename, run: startRename }, { label: "New space", icon: ICONS.plus, run: newSpace });
    const at = { x: r.left, y: r.bottom + 4 };
    items.push("-", { label: "Settings…", hint: shortcut("Ctrl+,"), run: () => send("openBrowserSettings") });
    if (state.update) items.push({ label: "Updates…", icon: ICONS.update, run: () => updates.show() });
    openMenu(at, items, spaceSelector);
    // Centred under the selector (openMenu keeps it inside the sidebar).
    const width = menu.offsetWidth;
    menu.style.left = `${Math.max(6, Math.min(r.left + r.width / 2 - width / 2, sidebar.clientWidth - width - 6))}px`;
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
      send("renameSpace", { space: state.space, name });
    }
  }

  spaceRename.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter") endRename(true);
    else if (e.key === "Escape") endRename(false);
    else return;
    e.preventDefault();
    send("focusContent");
  });
  spaceRename.addEventListener("blur", () => endRename(true));

  // ------------------------------------------------------------------ sidebar resizing

  const handle = $("#resize-handle");
  let sidebarResize = null;
  handle.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || sidebarResize) return;
    handle.setPointerCapture(e.pointerId);
    sidebarResize = { pointerId: e.pointerId, width: e.clientX, sentWidth: e.clientX, frame: null };
  });
  handle.addEventListener("pointermove", (e) => {
    const drag = sidebarResize;
    if (drag?.pointerId !== e.pointerId) return;
    drag.width = e.clientX;
    if (drag.frame !== null) return;
    drag.frame = requestAnimationFrame(() => {
      drag.frame = null;
      if (drag.width === drag.sentWidth) return;
      drag.sentWidth = drag.width;
      send("sidebarWidth", { width: drag.width });
    });
  });

  function endSidebarResize(e) {
    const drag = sidebarResize;
    if (drag?.pointerId !== e.pointerId) return;
    if (drag.frame !== null) cancelAnimationFrame(drag.frame);
    sidebarResize = null;
    return drag;
  }

  handle.addEventListener("pointerup", (e) => {
    const drag = endSidebarResize(e);
    if (drag && e.clientX !== drag.sentWidth) send("sidebarWidth", { width: e.clientX });
  });
  handle.addEventListener("pointercancel", endSidebarResize);
  handle.addEventListener("lostpointercapture", endSidebarResize);

  // ------------------------------------------------------------------ swiping between spaces

  const WHEEL_IDLE_MS = 110;
  const WHEEL_COMMIT_MS = 175;
  let spaceSwipe;
  let wheelIntent;
  let wheelTimer;
  let wheelLocked;

  function previewClone(element) {
    const clone = element.cloneNode(true);
    clone.removeAttribute("id");
    for (const child of clone.querySelectorAll("[id]")) child.removeAttribute("id");
    return clone;
  }

  function showSpacePreview(space, side) {
    const actions = previewClone(tabActions);
    const pinned = previewClone(pinnedLabel);
    updateTabSections(space, pinned, actions);

    const makeRow = (tab) => {
      const row = createTabRowElement(tab.id);
      updateTab(row, tab, true, space.active);
      return row;
    };
    const tabs = document.createElement("div");
    tabs.className = "space-tabs";
    tabs.append(...spaceRows(space, actions, makeRow, createGroupHeader));
    disposePreview();
    spacePreview.replaceChildren(pinned, tabs);
    if (space.agentTabs?.length) {
      const group = document.createElement("div");
      group.className = "agent-group";
      group.classList.toggle("folded", agentFolded(space.id));
      const heading = previewClone(agentToggle.closest(".section"));
      heading.querySelector("span").textContent = "Agent";
      const rows = document.createElement("div");
      rows.className = "agent-tabs";
      rows.append(...space.agentTabs.map(makeRow));
      group.append(heading, rows);
      spacePreview.append(group);
    }
    spacePreview.style.setProperty("--space-preview-offset", `${side * 100}%`);
    spacePreview.style.setProperty("--preview-chrome", space.chromeColor || "");
    setSpaceSurface(spacePreview, space.surfaceColor);
    spacePreview.hidden = false;
    flushSync();
    const active = spacePreview.querySelector(".tab.active:not([hidden])");
    spacePreview.scrollTop = active ? Math.max(0, active.offsetTop + active.offsetHeight - spacePreview.clientHeight) : 0;
  }

  function disposePreview() {
    for (const row of spacePreview.querySelectorAll(".tab")) removeTabRow(row);
    for (const header of spacePreview.querySelectorAll(".tab-group-header")) unmount(groupViews.get(header));
  }

  function clearSpaceSwipe() {
    if (!spaceSwipe) return;
    spaceSwipe.animation?.cancel();
    clearTimeout(spaceSwipe.ackTimer);
    spaceSwipe = null;
    spaceTrack.style.removeProperty("transform");
    spacePreview.hidden = true;
    disposePreview();
    spacePreview.replaceChildren();
  }

  function canSwipe(target, touch = false) {
    return state.sidebar !== "hidden" && state.spaces.length > 1 && !drag && !sidebarResize
      && menu.hidden && !state.commandBar && !target.closest(touch ? "input, #resize-handle" : "input");
  }

  function startSpaceSwipe(source) {
    spaceSwipe = { source, from: state.space, index: state.spaces.findIndex((space) => space.id === state.space), width: spaceTrack.clientWidth, offset: 0, distance: 0 };
    return spaceSwipe;
  }

  function moveSpaceSwipe(distance) {
    const swipe = spaceSwipe;
    const side = -Math.sign(distance);
    const id = state.spaces[swipe.index + side]?.id;
    const neighbor = side ? state.adjacentSpaces?.find((space) => space.id === id) : null;
    if (swipe.neighbor?.id !== neighbor?.id) {
      swipe.neighbor = neighbor;
      if (neighbor) showSpacePreview(neighbor, side);
      else spacePreview.hidden = true;
    }
    // There is no space past an end. A wheel reversal starts moving immediately from the edge.
    swipe.distance = neighbor || swipe.source === "touch" ? distance : 0;
    swipe.offset = neighbor ? side * -Math.min(swipe.width, Math.abs(distance)) : 0;
    spaceTrack.style.transform = `translateX(${swipe.offset}px)`;
  }

  function canCommitSpaceSwipe(swipe) {
    const distance = Math.abs(swipe.offset);
    const threshold = Math.min(52, swipe.width * 0.21);
    return !!swipe.neighbor && swipe.width > 0 && (distance >= threshold || (swipe.flick && distance >= 26));
  }

  function finishSpaceSwipe(allowSwitch) {
    const swipe = spaceSwipe;
    const commit = allowSwitch && canCommitSpaceSwipe(swipe);
    swipe.settling = true;
    const target = commit ? Math.sign(swipe.offset) * swipe.width : 0;
    const complete = () => {
      if (spaceSwipe !== swipe) return;
      swipe.animation = null;
      if (!commit) clearSpaceSwipe();
      else if (state.space === swipe.neighbor.id) renderState();
    };
    const from = spaceTrack.style.transform;
    const to = `translateX(${target}px)`;
    spaceTrack.style.transform = to;
    if (!swipe.offset || swipe.offset === target || matchMedia("(prefers-reduced-motion: reduce)").matches) complete();
    else {
      swipe.animation = spaceTrack.animate([{ transform: from }, { transform: to }], { duration: commit ? 145 : 120, easing: "ease-out" });
      swipe.animation.finished.then(complete, () => {});
    }
    if (commit) {
      // Let the host activate the tab while the preview slides into place.
      swipe.waiting = true;
      swipe.ackTimer = setTimeout(() => {
        if (spaceSwipe !== swipe) return;
        if (state.space === swipe.neighbor.id) renderState();
        else {
          resetWheel();
          clearSpaceSwipe();
        }
      }, 1250);
      send("switchSpace", { from: swipe.from, space: swipe.neighbor.id });
    }
    return commit;
  }

  sidebar.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch" || !event.isPrimary || !canSwipe(event.target, true)) return;
    if (spaceSwipe?.settling && !spaceSwipe.waiting) clearSpaceSwipe();
    if (spaceSwipe) return;
    Object.assign(startSpaceSwipe("touch"), { pointerId: event.pointerId, x: event.clientX, y: event.clientY });
  });
  sidebar.addEventListener("pointermove", (event) => {
    const swipe = spaceSwipe;
    if (swipe?.source !== "touch" || swipe.pointerId !== event.pointerId || swipe.settling) return;
    const dx = event.clientX - swipe.x;
    const dy = event.clientY - swipe.y;
    if (!swipe.axis && Math.max(Math.abs(dx), Math.abs(dy)) >= 8) {
      swipe.axis = Math.abs(dx) > Math.abs(dy) ? "horizontal" : "vertical";
      if (swipe.axis === "horizontal") sidebar.setPointerCapture(event.pointerId);
    }
    if (swipe.axis === "horizontal") moveSpaceSwipe(dx);
  });
  const endTouchSwipe = (event) => {
    const swipe = spaceSwipe;
    if (swipe?.source !== "touch" || swipe.pointerId !== event.pointerId || swipe.settling) return;
    if (event.type === "pointerup" && swipe.axis === "horizontal") moveSpaceSwipe(event.clientX - swipe.x);
    finishSpaceSwipe(event.type === "pointerup" && swipe.axis === "horizontal");
  };
  sidebar.addEventListener("pointerup", endTouchSwipe);
  sidebar.addEventListener("pointercancel", endTouchSwipe);
  sidebar.addEventListener("lostpointercapture", (event) => {
    if (event.target === sidebar) endTouchSwipe(event);
  });

  function resetWheel() {
    clearTimeout(wheelTimer);
    wheelIntent = wheelLocked = null;
  }

  function waitForWheelIdle(delay = WHEEL_IDLE_MS) {
    clearTimeout(wheelTimer);
    wheelTimer = setTimeout(() => {
      if (wheelLocked) resetWheel();
      else if (spaceSwipe?.source === "wheel" && !spaceSwipe.settling) settleWheelSwipe();
    }, delay);
  }

  function settleWheelSwipe() {
    const swipe = spaceSwipe;
    if (finishSpaceSwipe(true)) {
      wheelLocked = { direction: -Math.sign(swipe.offset), since: performance.now(), small: 0, reverse: 0, fresh: 0 };
      waitForWheelIdle();
    }
  }

  function takeFreshWheelGesture(dx, dy, now) {
    const momentum = wheelLocked;
    if (!momentum) return true;
    if (Math.abs(dx) < Math.abs(dy)) return false;
    const opposite = Math.sign(dx) !== momentum.direction;
    momentum.reverse = opposite ? momentum.reverse + dx : 0;
    const speed = Math.abs(dx);
    if (!opposite && speed >= 7 && (momentum.small >= 2 || momentum.fresh)) momentum.fresh += dx;
    else momentum.fresh = 0;
    const deliberateReverse = opposite && (speed >= 12 || Math.abs(momentum.reverse) >= 18);
    const newFlick = Math.abs(momentum.fresh) >= 17 && now - momentum.since >= 80;
    if (deliberateReverse || newFlick) {
      if (!spaceSwipe || (spaceSwipe.waiting && state.space === spaceSwipe.neighbor.id)) {
        if (spaceSwipe) renderState();
        resetWheel();
        const prior = (opposite ? momentum.reverse : momentum.fresh) - dx;
        if (prior) wheelIntent = { x: prior, y: 0, first: now, last: now };
        return true;
      }
    }
    momentum.small = speed <= 5 ? momentum.small + 1 : 0;
    waitForWheelIdle();
    return false;
  }

  function recordWheelIntent(dx, dy, now) {
    if (!wheelIntent || now - wheelIntent.last > WHEEL_IDLE_MS) wheelIntent = { x: 0, y: 0, first: now };
    const intent = wheelIntent;
    intent.last = now;
    intent.x += dx;
    intent.y += Math.abs(dy);
    if (Math.abs(intent.x) >= 6 && Math.abs(intent.x) >= intent.y) {
      wheelIntent = null;
      return intent;
    }
    // Once a vertical scroll is clear, its early motion should not count against a later swipe.
    if (intent.y > 14 && intent.y > Math.abs(intent.x) * 1.4) wheelIntent = null;
    return null;
  }

  sidebar.addEventListener("wheel", (event) => {
    if (event.ctrlKey || event.metaKey || !canSwipe(event.target)) return;
    const unit = event.deltaMode;
    const scale = unit === WheelEvent.DOM_DELTA_LINE ? 16 : unit === WheelEvent.DOM_DELTA_PAGE ? spaceTrack.clientWidth : 1;
    const dx = event.deltaX * scale;
    const dy = event.deltaY * scale;
    if (!dx) {
      if (Math.abs(dy) >= 6) wheelIntent = null;
      return;
    }
    const now = performance.now();
    if (!takeFreshWheelGesture(dx, dy, now)) {
      if (Math.abs(dx) >= Math.abs(dy)) event.preventDefault();
      return;
    }
    if (spaceSwipe?.settling && !spaceSwipe.waiting && Math.abs(dx) >= Math.abs(dy)) clearSpaceSwipe();
    if (spaceSwipe && (spaceSwipe.source !== "wheel" || spaceSwipe.settling)) return;
    const intent = spaceSwipe ? null : recordWheelIntent(dx, dy, now);
    if (!spaceSwipe && !intent) return;
    event.preventDefault();
    const swipe = spaceSwipe || startSpaceSwipe("wheel");
    const before = swipe.offset;
    const distance = swipe.distance - (intent?.x ?? dx);
    swipe.wheelStart ??= intent?.first ?? now;
    const elapsed = now - swipe.wheelStart;
    moveSpaceSwipe(distance);
    if (!swipe.neighbor) swipe.wheelStart = now;
    const reversal = before && (Math.sign(before) !== Math.sign(swipe.offset) || Math.abs(before) > Math.abs(swipe.offset));
    if (reversal) swipe.flick = false;
    else if (elapsed >= 14 && elapsed <= 100 && Math.abs(swipe.offset) >= 26 && Math.abs(swipe.offset) / elapsed >= 0.65) swipe.flick = true;

    if (canCommitSpaceSwipe(swipe)) {
      if (Math.abs(swipe.offset) === swipe.width) {
        settleWheelSwipe();
        return;
      }
      if (!swipe.wheelCommitAt || reversal && Math.abs(before - swipe.offset) >= 6) swipe.wheelCommitAt = now + WHEEL_COMMIT_MS;
    } else swipe.wheelCommitAt = null;
    const remaining = swipe.wheelCommitAt ? swipe.wheelCommitAt - performance.now() : WHEEL_IDLE_MS;
    waitForWheelIdle(Math.max(0, Math.min(WHEEL_IDLE_MS, remaining)));
  }, { passive: false });

  // ------------------------------------------------------------------ buttons

  $("#search").addEventListener("click", () => send("search"));
  $("#new-tab").addEventListener("click", () => send("newTab"));
  $("#list-fill").addEventListener("dblclick", () => send("newTab"));
  $("#archive-unpinned").addEventListener("click", () => send("clearToday"));
  archiveBtn.addEventListener("click", () => send("openArchive"));
  $("#open-library").addEventListener("click", () => send("openLibrary"));

  // Empty space in the top row starts a native window drag or toggles maximization.
  topbar.addEventListener("mousedown", (e) => {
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
    // The hints written into the page at load.
    for (const el of document.querySelectorAll("[title]")) el.title = keys(el.title);
    for (const el of document.querySelectorAll("kbd")) el.textContent = keys(el.textContent).replace(/^Ctrl$/, "⌘");
  }

  send("ready");
  for (const [key, get] of Object.entries({
    state: () => state, findTab: () => findTab, spaceSwipe: () => spaceSwipe,
    wheelLocked: () => wheelLocked, spaceTrack: () => spaceTrack,
  })) Object.defineProperty(window, key, { get, configurable: true });
  Object.assign(window, { send });
  return { toggleAgentGroup };
}
