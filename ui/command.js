// Command bar: type an address or a search, jump to an open tab, a bookmark or a page from
// history, run an action, ask the agent, or (in archive mode) reopen an archived tab.
// The host sends {type:"open", mode, text, tabs, active, suggestions, actions} and later {type:"closed"}.
// `actions`: [{name, label, detail?, keys?: ["Ctrl","J"]}]. With nothing typed the bar lists
// groups: Open tabs, Bookmarks and Recent (from `suggestions`), Actions.
// While you type we ask it for matching bookmarks and history ({cmd:"query", text, seq}) and it
// answers {type:"suggestions", seq, items}.
// We answer "present" once the opened state is on screen (the host reveals the window then),
// and submit {url, newTab} | switchTab {id} | restore {url} | ask {text, mentions?, background?} |
// runAction {name} | close. "height" keeps the window fitted to us.
// The composer's menus (ui/composer.js): "/" at the start runs a saved prompt and "@" mentions
// a tab, space or bookmark, shown in place of the results. "@" only opens a menu at the start,
// once there's a mention, or on the "Ask the agent" row, so name@example.com still navigates.
// Voice (ui/dictation.js): the host sends {type:"dictation", ...}; what's said here asks the
// agent. We send voice {on} | voiceEdit | voiceEscape | openSettings {page}.

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));

const $ = (sel) => document.querySelector(sel);
const box = $("#box");
const query = $("#query");
const results = $("#results");
const separateSplit = $("#split-separate");

const MAX_ITEMS = 10; // what fits in the bar's tallest window
const MAX_TAB_RESULTS = 7;
const MAX_TAB_RESULTS_WITH_PAGES = 4;
const MAX_ACTIONS = 3;
const QUERY_DELAY_MS = 45;
// With nothing typed: how many of each group.
const EMPTY_LIMITS = { tabs: 2, bookmarks: 2, recent: 1, actions: 3 };
// The window's tallest (COMMAND_MAX_HEIGHT_DIP in src/browser.rs), and what goes in it:
// the box (58 + 1 + 12), a row 38, a group heading 33. Rows past it are left out.
const MAX_HEIGHT = 520;
const fitsHeight = (list) => 71 + ($("#voice-bar")?.hidden === false ? 24 : 0) + 38 * list.length + 33 * new Set(list.map((i) => i.group).filter(Boolean)).size <= MAX_HEIGHT;
const ICONS = {
  search: '<svg viewBox="0 0 16 16"><circle cx="7.25" cy="7.25" r="4.5"/><path d="M10.5 10.5L13.5 13.5"/></svg>',
  globe: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6.2"/><path d="M1.8 8h12.4M8 1.8c-2.2 2.5-2.2 9.9 0 12.4M8 1.8c2.2 2.5 2.2 9.9 0 12.4"/></svg>',
  tab: '<svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="2.25"/><path d="M2 6.25h12"/></svg>',
  archive: '<svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="3.25" rx="1"/><path d="M3 6.25v5.5a1.25 1.25 0 0 0 1.25 1.25h7.5A1.25 1.25 0 0 0 13 11.75v-5.5M6.5 8.75h3"/></svg>',
  agent: '<svg viewBox="0 0 16 16"><path d="M2.75 4.75a2 2 0 0 1 2-2h6.5a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2H7.5L4.5 13.5v-2.25a2 2 0 0 1-1.75-2z"/><path d="M5.75 7h.01M8 7h.01M10.25 7h.01" stroke-width="1.9"/></svg>',
  split: '<svg viewBox="0 0 16 16"><rect x="1.75" y="3" width="12.5" height="10" rx="2"/><path d="M8 3v10"/></svg>',
  action: '<svg viewBox="0 0 16 16"><path d="M2.75 8h10.5M9.75 4.5L13.25 8l-3.5 3.5"/></svg>',
  star: '<svg viewBox="0 0 16 16"><path d="M8 2.25l1.7 3.6 3.9.5-2.9 2.7.75 3.9L8 11.05 4.55 12.95l.75-3.9-2.9-2.7 3.9-.5z"/></svg>',
  history: '<svg viewBox="0 0 16 16"><path d="M2.75 8a5.25 5.25 0 1 0 1.54-3.71M2.75 2.75V5.5H5.5M8 5.25V8l2 1.5"/></svg>',
};
const PLACEHOLDERS = { archive: "Search archived tabs", split: "Search tabs to split with" };
const PLACEHOLDER = "Search, go to a site, ask the agent, or run an action";

// On macOS the shortcuts use ⌘ (⌃ for Alt); key chips are written the Windows way.
const MAC = /^Mac/.test(navigator.platform);
const MAC_CHIPS = { Ctrl: "⌘", Alt: "⌃", Shift: "⇧" };
const chip = (key) => (MAC && MAC_CHIPS[key]) || key;

let open = false;
let mode = "current";
let tabs = [];
let openUrls = new Set();
let activeId = null;
let initialText = "";
let suggestions = []; // from the host: bookmarks and history, or archived tabs
let emptySuggestions = [];
let actions = []; // from the host: what can be run from here
let seq = 0; // edits invalidate older answers before the next request is sent
let queryTimer;
let lastQueryText = "";
let items = []; // the rows that can be chosen, in order
let rowEls = []; // their elements (group headings sit between them)
let selected = 0;

// Before the input's own listeners: while its menu is open it takes the arrows, Enter and Esc.
const composer = Composer.attach(query, {
  post: send,
  inline: box,
  gate: (kind, text) => mode !== "split" && (kind === "prompt" || text.trimStart().startsWith("@") || composer.hasMentions() || items[selected]?.kind === "ask"),
  onChange: () => update(),
  onMenu: (open) => {
    results.hidden = open;
    reportHeight();
  },
});

host.addEventListener("message", (event) => {
  const msg = event.data;
  if (msg.type === "open") {
    open = true;
    mode = msg.mode;
    box.dataset.mode = mode;
    separateSplit.hidden = mode !== "split";
    separateSplit.disabled = !msg.canSeparate;
    if (mode === "split") {
      dictation.reset();
      voiceMsg = null;
      renderVoice();
    }
    tabs = msg.tabs || [];
    openUrls = new Set(tabs.map((tab) => tab.url));
    activeId = msg.active;
    initialText = msg.text || "";
    suggestions = msg.suggestions || [];
    emptySuggestions = suggestions;
    actions = Array.isArray(msg.actions) ? msg.actions : [];
    resetQuery(initialText.trim());
    composer.setText(initialText);
    query.placeholder = PLACEHOLDERS[mode] || PLACEHOLDER;
    query.setAttribute("aria-label", query.placeholder);
    update(true); // the host sent the suggestions for this text along with it
    query.focus();
    query.select();
    // Three frames, as for the tabs (`frame_signal_script` in browser.rs): the new content is
    // laid out, drawn, and that frame reaches the screen. Revealing the window any earlier can
    // show for a moment what it held when it was last closed.
    requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => {
      if (open) send("present", { height: box.offsetHeight });
    })));
  } else if (msg.type === "suggestions") {
    if (!open || msg.seq !== seq) return;
    suggestions = msg.items || [];
    if (!lastQueryText) emptySuggestions = suggestions;
    update(true);
  } else if (msg.type === "composerItems") {
    composer.receive(msg);
  } else if (msg.type === "dictation" && mode !== "split") {
    voiceMsg = msg;
    dictation.update(msg);
    renderVoice();
  } else if (msg.type === "closed") {
    // Hidden by now: reset for next time.
    open = false;
    resetQuery("");
    composer.clear();
    dictation.reset();
    voiceMsg = null;
    renderVoice();
    items = [];
    suggestions = [];
    emptySuggestions = [];
    actions = [];
    render();
  }
});

function resetQuery(text) {
  clearTimeout(queryTimer);
  lastQueryText = text;
  return ++seq;
}

// ------------------------------------------------------------------ results

function host_(url) {
  try {
    return new URL(url).host.replace(/^www\./, "");
  } catch {
    return url;
  }
}

function ago(secs) {
  const d = Date.now() / 1000 - secs;
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)} min ago`;
  if (d < 86400) return `${Math.floor(d / 3600)} h ago`;
  return `${Math.floor(d / 86400)} d ago`;
}

/** Every word of what was typed appears in the title or address. */
function matches(words, ...fields) {
  const hay = fields.join(" ").toLowerCase();
  return words.every((w) => hay.includes(w));
}

const tabItem = (t, group) => ({
  kind: "tab",
  key: `t:${t.id}`,
  id: t.id,
  group,
  label: t.title || host_(t.url),
  detail: t.space ? `${host_(t.url)} · ${t.space}` : host_(t.url),
  hint: "",
  keys: t.keys,
  verb: "Switch to tab",
  favicon: t.favicon,
  icon: ICONS.tab,
});
const pageItem = (s, group) => ({
  kind: s.kind,
  key: `p:${s.url}`,
  url: s.url,
  group,
  label: s.title || host_(s.url),
  detail: host_(s.url),
  hint: s.kind === "bookmark" ? "Bookmark" : ago(s.at),
  verb: "Open",
  favicon: s.favicon,
  icon: s.kind === "bookmark" ? ICONS.star : ICONS.history,
});
const actionItem = (a, group) => ({
  kind: "action",
  key: `x:${a.name}`,
  name: a.name,
  group,
  label: a.label,
  detail: a.detail || "",
  keys: a.keys,
  verb: "Run",
  // `icon` (agent, split, archive, …) if the host names one; else guessed from the label.
  icon: ICONS[a.icon] || ICONS[(/\b(agent|split|archive)\b/i.exec(a.label)?.[1] || "action").toLowerCase()],
});

/** `fromHost`: new suggestions arrived; keep the selected row if it's still there. */
function update(fromHost = false) {
  const text = query.value.trim();
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const keep = fromHost ? items[selected]?.key : null;
  const splitTabs = mode === "split" ? tabs.filter((tab) => matches(words, tab.title, tab.url)) : null;
  // A query edit can leave the same candidates (for example, changing case). Keep the
  // keyboard selection, scroll position, and existing rows when there's nothing to redraw.
  if (!fromHost && splitTabs?.length && splitTabs.length === items.length &&
      splitTabs.every((tab, i) => tab.id === items[i].id)) return;
  items = [];

  if (splitTabs) {
    items = splitTabs.map((tab) => ({
      ...tabItem(tab), label: tab.title || host_(tab.url) || "Loading…", verb: "Split with tab",
    }));
  } else if (mode === "archive") {
    const pages = text ? suggestions : emptySuggestions;
    for (const s of pages.filter((s) => matches(words, s.title, s.url)).slice(0, MAX_ITEMS)) {
      items.push({
        kind: "archived",
        key: `a:${s.url}`,
        url: s.url,
        label: s.title || host_(s.url),
        detail: host_(s.url),
        hint: `Archived ${ago(s.at)}`,
        verb: "Restore",
        favicon: s.favicon,
        icon: ICONS.archive,
      });
    }
  } else if (!text) {
    // Nothing typed: what you might want, in groups.
    const others = tabs.filter((t) => t.id !== activeId);
    items.push(...others.slice(0, EMPTY_LIMITS.tabs).map((t) => tabItem(t, "Open tabs")));
    const fresh = emptySuggestions.filter((s) => !openUrls.has(s.url));
    items.push(...fresh.filter((s) => s.kind === "bookmark").slice(0, EMPTY_LIMITS.bookmarks).map((s) => pageItem(s, "Bookmarks")));
    items.push(...fresh.filter((s) => s.kind === "history").slice(0, EMPTY_LIMITS.recent).map((s) => pageItem(s, "Recent")));
    items.push(...actions.slice(0, EMPTY_LIMITS.actions).map((a) => actionItem(a, "Actions")));
  } else {
    const goUrl = addressToUrl(text);
    const isSearch = goUrl.startsWith(SEARCH_URL);
    items.push({
      kind: "go",
      key: "go",
      url: goUrl,
      label: isSearch ? text : goUrl,
      detail: isSearch ? "Google Search" : "",
      hint: "",
      verb: isSearch ? "Search" : mode === "newTab" ? "Open in new tab" : "Open",
      icon: isSearch ? ICONS.search : ICONS.globe,
    });
    // Skip the lists while the box still holds the current page's address, since
    // everything would "match" it.
    if (text !== initialText.trim()) {
      // Words, not an address: the agent can take them as a request. With a mention or a
      // saved prompt in it, that's surely what it is: asking comes first.
      const forAgent = composer.hasMentions() || composer.prompted();
      if (isSearch || forAgent) {
        items[forAgent ? "unshift" : "push"]({
          kind: "ask",
          key: "ask",
          text,
          label: `Ask the agent: “${text}”`,
          detail: "",
          hint: "",
          verb: "Ask",
          icon: ICONS.agent,
        });
      }
      // Answers to an older query still match as long as every word does.
      const pages = suggestions.filter((s) => !openUrls.has(s.url) && s.url !== goUrl && matches(words, s.title, s.url));
      const found = actions.filter((a) => matches(words, a.label, a.detail || "")).slice(0, MAX_ACTIONS);
      const tabLimit = pages.length || found.length ? MAX_TAB_RESULTS_WITH_PAGES : MAX_TAB_RESULTS;
      const tabMatches = tabs.filter((t) => t.id !== activeId && matches(words, t.title, t.url));
      items.push(...tabMatches.slice(0, tabLimit).map((t) => tabItem(t, "Open tabs")));
      const room = MAX_ITEMS - items.length - found.length;
      items.push(...pages.slice(0, Math.max(0, room)).map((s) => pageItem(s, "Bookmarks and history")));
      items.push(...found.slice(0, MAX_ITEMS - items.length).map((a) => actionItem(a, "Actions")));
    }
  }
  while (mode !== "split" && items.length && !fitsHeight(items)) items.pop();
  // The local rows respond immediately. Send only the latest edit after a short pause.
  if (!fromHost && open && mode !== "split" && text !== lastQueryText) {
    const request = resetQuery(text);
    if (mode === "archive" || (text && text !== initialText.trim())) {
      queryTimer = setTimeout(() => {
        if (open && seq === request) send("query", { text, seq: request });
      }, QUERY_DELAY_MS);
    }
  }
  const kept = keep ? items.findIndex((i) => i.key === keep) : -1;
  selected = kept >= 0 ? kept : 0;
  if (mode === "split") results.scrollTop = 0;
  render();
}

function keyChips(keys) {
  const span = document.createElement("span");
  span.className = "keys";
  for (const k of keys) {
    const kbd = document.createElement("kbd");
    kbd.textContent = chip(k);
    span.append(kbd);
  }
  return span;
}

function render() {
  const nodes = [];
  rowEls = [];
  let group = null;
  items.forEach((item, i) => {
    if (item.group && item.group !== group) {
      const heading = document.createElement("li");
      heading.className = "group";
      heading.setAttribute("role", "presentation");
      heading.textContent = item.group;
      nodes.push(heading);
    }
    group = item.group || null;
    const li = document.createElement("li");
    li.className = "result" + (i === selected ? " selected" : "");
    li.setAttribute("role", "option");
    li.setAttribute("aria-selected", String(i === selected));
    const icon = document.createElement("span");
    icon.className = "icon";
    if (item.favicon) {
      const img = document.createElement("img");
      img.src = item.favicon;
      img.onerror = () => (icon.innerHTML = item.icon || ICONS.tab);
      icon.append(img);
    } else {
      icon.innerHTML = item.icon || ICONS.tab;
    }
    const label = document.createElement("span");
    label.className = "label";
    label.textContent = item.label;
    const detail = document.createElement("span");
    detail.className = "detail";
    if (item.detail && item.detail !== item.label) detail.textContent = item.detail;
    li.append(icon, label, detail);
    // Not selected: its keys, or a word about it. Selected: what Enter does.
    if (item.keys?.length) li.append(keyChips(item.keys));
    else if (item.hint) {
      const hint = document.createElement("span");
      hint.className = "hint";
      hint.textContent = item.hint;
      li.append(hint);
    }
    // Asking the agent has a second action: a task of its own that never changes what's on
    // screen (also Alt+Enter).
    if (item.kind === "ask") {
      const bg = document.createElement("button");
      bg.type = "button";
      bg.className = "alt-action";
      bg.tabIndex = -1;
      bg.textContent = "Run in the background";
      bg.title = MAC ? "⌥↵" : "Alt+Enter";
      bg.addEventListener("mousedown", (e) => {
        e.preventDefault();
        e.stopPropagation();
        choose(item, true);
      });
      li.append(bg);
    }
    const enter = document.createElement("span");
    enter.className = "enter-hint";
    const verb = document.createElement("span");
    verb.className = "verb";
    verb.textContent = item.verb;
    const kbd = document.createElement("kbd");
    kbd.textContent = "Enter";
    enter.append(verb, kbd);
    li.append(enter);
    li.addEventListener("mousemove", () => select(i));
    li.addEventListener("mousedown", (e) => {
      e.preventDefault(); // keep focus in the input
      choose(item);
    });
    rowEls.push(li);
    nodes.push(li);
  });
  results.replaceChildren(...nodes);
  if (open && !items.length && (mode === "archive" || mode === "split")) {
    const li = document.createElement("li");
    li.className = "empty";
    if (mode === "split") li.textContent = query.value.trim() ? "No matching tabs" : "No other tabs to split with in this space";
    else li.textContent = query.value.trim() ? "No archived tabs match" : "Tabs you close, and today tabs left unused for 12 hours, show up here";
    results.append(li);
  }
  if (!open || mode !== "split") reportHeight();
}

function select(i, scroll = false) {
  if (i === selected || !items[i]) return;
  rowEls[selected]?.classList.remove("selected");
  rowEls[selected]?.setAttribute("aria-selected", "false");
  selected = i;
  rowEls[selected].classList.add("selected");
  rowEls[selected].setAttribute("aria-selected", "true");
  if (scroll) rowEls[selected].scrollIntoView({ block: "nearest", inline: "nearest" });
}

let lastHeight = 0;
function reportHeight() {
  const height = box.offsetHeight;
  if (height !== lastHeight) {
    lastHeight = height;
    send("height", { height });
  }
}

new ResizeObserver(() => { if (open && mode === "split") reportHeight(); }).observe(box);

// ------------------------------------------------------------------ actions

function choose(item, background = false) {
  if (!item || !open) return;
  open = false;
  if (mode === "split") send("splitWith", { source: activeId, id: item.id });
  else if (item.kind === "tab") send("switchTab", { id: item.id });
  else if (item.kind === "archived") send("restore", { url: item.url });
  else if (item.kind === "ask") {
    const { mentions } = composer.value();
    const msg = { text: item.text };
    if (mentions.length) msg.mentions = mentions;
    if (background) msg.background = true;
    send("ask", msg);
  }
  else if (item.kind === "action") send("runAction", { name: item.name });
  else send("submit", { url: item.url, newTab: mode === "newTab" });
}

separateSplit.addEventListener("click", () => {
  if (!open || mode !== "split" || separateSplit.disabled) return;
  open = false;
  send("separateSplit", { source: activeId });
});
separateSplit.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    open = false;
    send("close");
  }
});

// ------------------------------------------------------------------ voice

let voiceMsg = null;
const dictation = dictationField({
  field: query,
  ghost: $("#cmd-ghost"),
  changed: () => update(),
  submit: askNow,
});

/** Spoken words ask the agent, whatever they look like. */
function askNow() {
  const text = query.value.trim();
  if (text && open) {
    open = false;
    send("ask", { text });
  }
}

function renderVoice() {
  const mic = $("#mic");
  const on = dictation.listening;
  mic.classList.toggle("on", on);
  mic.setAttribute("aria-pressed", String(on));
  const key = voiceMsg?.key || (MAC ? "⌃Space" : "Ctrl+Space");
  mic.title = on ? `Stop listening (${key})` : `Hold to talk to the agent (${key}), or click`;
  const st = dictationStatus(voiceMsg);
  const bar = $("#voice-bar");
  const was = bar.hidden;
  bar.hidden = !st;
  bar.className = `voice-bar${st?.kind === "error" ? " error" : ""}`;
  if (st) {
    const parts = [];
    if (st.kind === "listening" || st.kind === "finishing") parts.push('<span class="rec"></span>');
    const text = document.createElement("span");
    text.textContent = st.kind === "listening" || st.kind === "finishing" ? `${st.text}… ${st.notice || ""}`.trim() : st.text;
    bar.replaceChildren();
    bar.insertAdjacentHTML("beforeend", parts.join(""));
    bar.append(text);
    if (st.kind === "countdown") bar.insertAdjacentHTML("beforeend", '<button type="button" data-voice-edit>Edit</button>');
    if (st.settings) bar.insertAdjacentHTML("beforeend", `<button type="button" data-settings="${st.settings === "speech" ? "speech" : "microphone"}">Open settings</button>`);
  }
  if (was !== bar.hidden) reportHeight();
}

function voiceEdit() {
  if (dictation.takeBack()) {
    send("voiceEdit");
    renderVoice();
    return true;
  }
  return false;
}

holdToTalk($("#mic"), send);
renderVoice();
$("#voice-bar").addEventListener("mousedown", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  e.preventDefault();
  if (b.dataset.settings) send("openSettings", { page: b.dataset.settings });
  else if (b.dataset.voiceEdit !== undefined) voiceEdit();
});
query.addEventListener("mousedown", voiceEdit);

query.addEventListener("input", () => update());
query.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && dictation.listening) {
    e.preventDefault();
    send("voiceEscape");
    return;
  }
  // During the countdown Enter asks right away, Esc keeps the text unsent, and any other
  // key edits it.
  if (e.key === "Enter" && dictation.counting) {
    e.preventDefault();
    voiceEdit();
    askNow();
    return;
  }
  if (e.key === "Escape" && voiceEdit()) {
    e.preventDefault();
    return;
  }
  if (!["Control", "Shift", "Alt", "Meta"].includes(e.key)) voiceEdit();
  if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !items.length) return;
  if (e.key === "ArrowDown") select((selected + 1) % items.length, true);
  else if (e.key === "ArrowUp") select((selected - 1 + items.length) % items.length, true);
  else if (e.key === "Escape") {
    open = false;
    send("close");
  } else return;
  e.preventDefault();
});
$("#form").addEventListener("submit", (e) => {
  e.preventDefault();
  choose(items[selected]);
});
// Alt+Enter on the agent's rows: run it in the background.
query.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && e.altKey && items[selected]?.kind === "ask" && !dictation.counting) {
    e.preventDefault();
    e.stopImmediatePropagation();
    choose(items[selected], true);
  }
}, true);
document.addEventListener("contextmenu", (e) => {
  if (e.target !== query) e.preventDefault();
});

send("ready");
