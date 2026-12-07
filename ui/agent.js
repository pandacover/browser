// The agent's page: the panel (beside the page in the last card) or the dock (a small card
// over the page while the agent works with the panel closed). The host decides which.
//
// The host sends {type:"state", mode:"panel"|"dock", setup, provider, models, effort, efforts,
// chat:{id, title, rows}, live:{text, note, tool}, phase:"idle"|"thinking"|"acting"|"asking",
// step, paused:null|{by:"input"|"takeover", long}, ask:{kind:"ask"|"handoff", ...}, tab, current,
// here, lastRun, dockText, history, keepChats, keepChoices, draft, draftSeq, focus, keys, memory}.
// history: saved chats, newest first; keepChoices: [{value, label}].
// memory, only while the memory view is open: {enabled, about:[{index, text}],
// sites:[{host, file, notes:[{index, text}]}]}.
// Rows: {id, kind:"user"|"text"|"note"|"notice"|"error"|"step"|"resume"|"memory", text, detail,
// state?, undo?, link?, memoryId?, undone?}.
// A long task's check-in is an ask like any other ("Keep going" / "Stop here").
//
// We send: ready | send {text} | sendNow {text} | takeOver | resume | stop | approve {id, yes} | undo {id} | setup {provider, key} |
// signIn | cancelSignIn | changeProvider | closeSetup | useProvider {provider} | forget {provider} |
// chooseModel {model} | effort {effort} | newChat | openChat {id} | deleteChat {id} |
// deleteAllChats | keepChats {keep} | continue | close | open | showMe | openLink {url} |
// size {width, height} (dock) | focusPage | memoryOpen | memoryClose | memoryEdit {file, index, text} |
// memoryDelete {file, index} | memorySetEnabled {on} | memoryForgetAll | memoryUndo {id} | notes |
// closeNotes | noteSave {name, text, seq} | noteOff {name, off} | noteDelete {name}.
// While Settings' site notes are open, state.notes is {list:[{name, title, builtIn, copy,
// learned, on, matches, text}], errors:[{file, error}], template, saved, failed, error}.
// Keys never come back from the host: setup only shows "…4f2a".

const host = window.chrome.webview;
const send = (cmd, extra = {}) => host.postMessage(JSON.stringify({ cmd, ...extra }));
const $ = (sel) => document.querySelector(sel);
const MAC = /^Mac/.test(navigator.platform);

const I = {
  plus: '<svg viewBox="0 0 16 16"><path d="M8 3.25v9.5M3.25 8h9.5"/></svg>',
  x: '<svg viewBox="0 0 16 16"><path d="M4.25 4.25l7.5 7.5M11.75 4.25l-7.5 7.5"/></svg>',
  chev: '<svg viewBox="0 0 16 16"><path d="M5.25 6.75L8 9.5l2.75-2.75"/></svg>',
  right: '<svg viewBox="0 0 16 16"><path d="M6.25 3.5L10.75 8l-4.5 4.5"/></svg>',
  up: '<svg viewBox="0 0 16 16"><path d="M8 12.75V3.5M4.25 7.25L8 3.5l3.75 3.75"/></svg>',
  check: '<svg viewBox="0 0 16 16"><path d="M3.75 8.25l2.75 2.75 5.75-6"/></svg>',
  spinner: '<svg viewBox="0 0 16 16"><path d="M8 2.25a5.75 5.75 0 1 0 5.75 5.75"/></svg>',
  warn: '<svg viewBox="0 0 16 16"><path d="M7.13 2.75a1 1 0 0 1 1.74 0l5.2 9.25a1 1 0 0 1-.87 1.5H2.8a1 1 0 0 1-.87-1.5z"/><path d="M8 6.5v2.75M8 11.25h.01"/></svg>',
  hand: '<svg viewBox="0 0 16 16"><path d="M8 2l5 2v3.75c0 3-2.1 5.15-5 6.25-2.9-1.1-5-3.25-5-6.25V4z"/></svg>',
  shield: '<svg viewBox="0 0 16 16"><path d="M8 2l5 2v3.75c0 3-2.1 5.15-5 6.25-2.9-1.1-5-3.25-5-6.25V4z"/><path d="M6 8l1.5 1.5L10.25 6.5"/></svg>',
  eye: '<svg viewBox="0 0 16 16"><path d="M1.75 8S4 3.75 8 3.75 14.25 8 14.25 8 12 12.25 8 12.25 1.75 8 1.75 8z"/><circle cx="8" cy="8" r="2"/></svg>',
  history: '<svg viewBox="0 0 16 16"><path d="M2.75 8a5.25 5.25 0 1 0 1.54-3.71M2.75 2.75V5.5H5.5M8 5.25V8l2 1.5"/></svg>',
  key: '<svg viewBox="0 0 16 16"><circle cx="5.25" cy="10.75" r="2.75"/><path d="M7.25 8.75l6-6M11 5l1.75 1.75"/></svg>',
  open: '<svg viewBox="0 0 16 16"><path d="M9 2.75h4.25V7M13.25 2.75L7.5 8.5M11.75 9.5v2.75a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1H6.5"/></svg>',
  bubble: '<svg viewBox="0 0 16 16"><path d="M8 2.5c3.2 0 5.5 2.1 5.5 4.75S11.2 12 8 12c-.6 0-1.2-.07-1.75-.2L3 13.25l.75-2.6C2.97 9.8 2.5 8.6 2.5 7.25 2.5 4.6 4.8 2.5 8 2.5z"/></svg>',
  globe: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M2 8h12M8 2c-2.1 2.4-2.1 9.6 0 12M8 2c2.1 2.4 2.1 9.6 0 12"/></svg>',
  swap: '<svg viewBox="0 0 16 16"><path d="M3 5.5h9.5M10 3l2.5 2.5L10 8M13 10.5H3.5M6 8l-2.5 2.5L6 13"/></svg>',
  note: '<svg viewBox="0 0 16 16"><path d="M4.25 2.75h7.5v10.5L8 10.75l-3.75 2.5z"/></svg>',
  read: '<svg viewBox="0 0 16 16"><path d="M3.75 2.75h5.5l3 3v7.5h-8.5zM9.25 2.75v3h3M6 8.5h4M6 10.75h2.75"/></svg>',
  skip: '<svg viewBox="0 0 16 16"><path d="M4.5 8h7"/></svg>',
  pause: '<svg viewBox="0 0 16 16"><path d="M6 4v8M10 4v8"/></svg>',
};

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const keyLabel = (k) => (MAC ? k.replace("Ctrl+", "⌘") : k);

let state = null;
let mode = "";
let lastDraftSeq = 0;
let lastFocus = 0;
let unfolded = new Set(); // step groups the user opened
let shown = new Set(); // notes about ignored page text the user opened
let folded = new Set(); // ...or closed
let setupChoice = ""; // which key form is open
let allChats = false; // the chat menu shows every saved chat, not just the 20 newest
const MENU_CHATS = 20;
let openSites = new Set(); // site groups open in the memory view
let noteEdit = null; // the site note being edited: {name ("" for a new one), text}
let noteSeq = 0;
let noteWaiting = 0; // the save the host hasn't answered yet

// ------------------------------------------------------------------ helpers

/** The provider's little mark. */
function mark(id) {
  if (id === "chatgpt") return `<span class="mark chatgpt">${I.bubble}</span>`;
  return `<span class="mark ${esc(id)}">${id === "anthropic" ? "A" : "O"}</span>`;
}

function favicon(tab) {
  if (tab && tab.favicon && /^(https?:|data:image\/)/.test(tab.favicon)) return `<img class="fav" src="${esc(tab.favicon)}" alt="">`;
  return `<span class="fav-blank">${I.globe}</span>`;
}

/** The agent's answers: paragraphs, "- " lists, **bold** and `code`. Escaped first. */
function rich(text) {
  const inline = (s) => esc(s).replace(/\*\*(.+?)\*\*/g, "<b>$1</b>").replace(/`([^`]+)`/g, "<code>$1</code>");
  const out = [];
  let list = null;
  for (const line of String(text).split("\n")) {
    const item = /^\s*(?:[-*•]|\d+[.)])\s+(.*)$/.exec(line);
    if (item) {
      if (!list) list = [];
      list.push(`<li>${inline(item[1])}</li>`);
      continue;
    }
    if (list) {
      out.push(`<ul>${list.join("")}</ul>`);
      list = null;
    }
    if (line.trim()) out.push(`<p>${inline(line)}</p>`);
  }
  if (list) out.push(`<ul>${list.join("")}</ul>`);
  return out.join("");
}

/** Put `blocks` ([{key, html}]) into `box`, touching only what changed. */
function reconcile(box, blocks) {
  const old = new Map([...box.children].map((el) => [el.dataset.key, el]));
  let prev = null;
  for (const b of blocks) {
    let el = old.get(b.key);
    old.delete(b.key);
    if (!el || el._html !== b.html) {
      const t = document.createElement("template");
      t.innerHTML = b.html.trim();
      const fresh = t.content.firstElementChild;
      if (el) el.replaceWith(fresh);
      else if (b.enter !== false) fresh.classList.add("enter");
      el = fresh;
      el._html = b.html;
      el.dataset.key = b.key;
    }
    const want = prev ? prev.nextElementSibling : box.firstElementChild;
    if (want !== el) box.insertBefore(el, want);
    prev = el;
  }
  for (const el of old.values()) el.remove();
}

// ------------------------------------------------------------------ transcript

const STEP_ICON = { run: I.spinner, done: I.check, fail: I.warn, declined: I.x, skipped: I.skip };

function stepHtml(r) {
  const undo = r.undo ? `<button class="undo" data-undo="${r.id}">Undo</button>` : "";
  const detail = r.detail ? `<small>${esc(r.detail)}</small>` : "";
  return `<div class="step ${esc(r.state)}"><span class="node">${STEP_ICON[r.state] || I.check}</span><span class="what"><span>${esc(r.text)}</span>${detail}</span>${undo}</div>`;
}

function askHtml(a) {
  if (!a) return "";
  if (a.kind === "handoff") {
    // The user does a step in the page: no "No", Stop ends the task (Esc too).
    return `<div class="ask handoff" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    <div class="actions"><button class="btn-quiet solo" data-act="showMe">Show me</button><button class="btn-primary" data-approve="yes">${esc(a.yes)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button><button class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button></div>
  </div>`;
  }
  return `<div class="ask ${a.warn ? "warn" : ""}" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${a.warn ? I.warn : I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    ${a.context ? `<p class="context">${esc(a.context)}</p>` : ""}
    ${a.url ? `<div class="url">${esc(a.url)}</div>` : ""}
    ${a.items && a.items.length ? `<ul class="items">${a.items.map((t) => `<li>${esc(t)}</li>`).join("")}</ul>` : ""}
    ${a.preview ? `<div class="preview">${esc(a.preview)}</div>` : ""}
    ${a.warning ? `<p class="warning">${I.warn}<span>${esc(a.warning)}</span></p>` : ""}
    <div class="actions"><button class="btn-primary" data-approve="yes">${esc(a.yes)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button><button class="btn-quiet" data-approve="no">${esc(a.no)}<kbd>Esc</kbd></button></div>
  </div>`;
}

/** The task waits while the user uses its tab (a click there, or Take over). */
const pausedText = (p) => (p.long ? "Paused. Continue when you're done." : "Paused while you use this tab");
const resumeLabel = (p) => (p.by === "takeover" ? "Hand back" : "Continue");
function pausedHtml(p) {
  return `<div class="ask paused">
    <div class="ask-head"><span class="ico">${I.pause}</span><div><h3>${esc(pausedText(p))}</h3><p>The agent goes on from the page as you leave it.</p></div></div>
    <div class="actions"><button class="btn-primary solo" data-act="resume">${resumeLabel(p)}</button><button class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button></div>
  </div>`;
}

function renderTranscript() {
  const s = state;
  const rows = s.chat.rows;
  const blocks = [];
  const running = s.phase !== "idle";
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i];
    if (r.kind === "step") {
      // A run of steps is one group, with a head that folds it.
      const group = [];
      while (i < rows.length && rows[i].kind === "step") group.push(rows[i++]);
      i--;
      const key = `g${group[0].id}`;
      const last = i === rows.length - 1;
      // The last run's time goes on its last group of steps (its answer usually follows), and
      // not on an older task's steps when the last one took none.
      const lastGroup = !rows.slice(i + 1).some((r) => r.kind === "step" || r.kind === "user");
      const active = group.some((g) => g.state === "run") || (last && running);
      const isFolded = !active && (folded.has(key) || (!unfolded.has(key) && !(last && running)));
      const n = group.length;
      const secs = lastGroup && !running && s.lastRun ? ` · ${s.lastRun.secs} s` : "";
      const head = active
        ? `<button class="steps-head" data-fold="${key}"><span class="spin">${I.spinner}</span>Working</button>`
        : `<button class="steps-head" data-fold="${key}">${I.check}<span class="num">${n} ${n === 1 ? "step" : "steps"}${secs}</span>${isFolded ? I.right : I.chev}</button>`;
      blocks.push({ key, html: `<div class="steps ${isFolded ? "folded" : ""}">${head}${group.map(stepHtml).join("")}</div>` });
      continue;
    }
    const key = `r${r.id}`;
    if (r.kind === "user") blocks.push({ key, html: `<div class="msg-user">${esc(r.text)}</div>` });
    else if (r.kind === "text") blocks.push({ key, html: `<div class="msg-agent">${rich(r.text)}</div>` });
    else if (r.kind === "note" && r.detail) {
      // Text a page aimed at the agent, kept from it: what was there, under Show.
      const open = shown.has(r.id);
      blocks.push({ key, html: `<div class="flag-note"><div class="flag-head">${I.shield}<span class="flag-text">${esc(r.text)}</span><button class="link" data-show="${r.id}" aria-expanded="${open}">${open ? "Hide" : "Show"}</button></div><div class="flag-detail"${open ? "" : " hidden"}>${esc(r.detail)}</div></div>` });
    } else if (r.kind === "note") blocks.push({ key, html: `<div class="divider-note">${esc(r.text)}</div>` });
    else if (r.kind === "notice") blocks.push({ key, html: `<div class="notice">${I.shield}<span>${esc(r.text)}</span></div>` });
    else if (r.kind === "resume") {
      const go = running ? "" : `<button class="btn-quiet solo" data-act="continue">Continue</button>`;
      blocks.push({ key, html: `<div class="resume">${I.warn}<span>${esc(r.text)}</span>${go}</div>` });
    }
    else if (r.kind === "memory") {
      const end = r.undone ? `<span class="undone">Undone</span>` : `<button class="link" data-mem-undo="${r.memoryId}">Undo</button>`;
      blocks.push({ key, html: `<div class="memory-row ${r.undone ? "is-undone" : ""}">${I.note}<span class="t">${esc(r.text)}</span>${end}</div>` });
    }
    else if (r.kind === "error") {
      const link = r.link ? `<button class="link" data-link="${esc(r.link.url)}">${esc(r.link.label)}</button>` : "";
      blocks.push({ key, html: `<div class="msg-error">${I.warn}<div class="body">${esc(r.text)}${link ? `<br>${link}` : ""}</div></div>` });
    }
  }
  if (s.ask) blocks.push({ key: `ask${s.ask.id}`, html: askHtml(s.ask) });
  else if (s.paused) blocks.push({ key: "paused", html: pausedHtml(s.paused) });
  if (s.phase === "thinking") {
    if (s.live.text) blocks.push({ key: "live", html: `<div class="msg-agent partial">${rich(s.live.text)}</div>`, enter: false });
    else blocks.push({ key: "live-wait", html: `<div class="thinking"><span class="dot"></span><span class="shim">${esc(s.live.note || s.live.tool || "Thinking")}</span></div>` });
  }
  const box = $("#transcript");
  const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  reconcile(box, blocks);
  if (atBottom) box.scrollTop = box.scrollHeight;
}

// ------------------------------------------------------------------ setup

function renderSetup() {
  const su = state.setup;
  const hints = su.hints || {};
  const store = MAC ? "your Keychain" : "Windows Credential Manager";
  const keyform = (id, ph, site, url) => {
    const saved = hints[id]
      ? `<div class="fine">${I.key}<span>Saved key ${esc(hints[id])}. <button type="button" class="link" data-use="${id}">Use it</button> · <button type="button" class="link" data-forget="${id}">Remove it</button></span></div>`
      : "";
    return `<form class="keyform" data-key="${id}">
      <div class="keyfield"><input name="key" type="password" placeholder="${ph}" spellcheck="false" autocomplete="off" aria-label="API key"><button class="btn-primary solo">Connect</button></div>
      ${saved}
      <div class="fine">${I.shield}<span>Saved in ${store}. Web pages and this panel never see it again.</span></div>
      <div class="fine">${I.open}<span>No key yet? <button type="button" class="link" data-link="${url}">Create one at ${site}</button></span></div>
    </form>`;
  };
  const option = (id, title, sub) => {
    const open = setupChoice === id;
    return `<button class="option ${open ? "open" : ""}" data-choice="${id}">${mark(id)}<span class="t"><b>${title}</b><span>${esc(hints[id] ? `Key ${hints[id]} saved` : sub)}</span></span>${I.right.replace("<svg", '<svg class="chev"')}</button>`;
  };
  const chatgpt = su.waiting
    ? `<div class="waiting"><span class="spin"></span><span class="grow">Finish signing in on the <b>ChatGPT</b> tab that just opened. The agent can't see that tab.</span><button type="button" class="btn-quiet solo" data-act="cancelSignIn">Cancel</button></div>`
    : hints.chatgpt
      ? `<div class="under">Signed in as ${esc(hints.chatgpt)}. <button type="button" class="link" data-forget="chatgpt">Sign out</button></div>`
      : `<div class="under">Uses your Plus or Pro plan, no key needed</div>`;
  const html = `
    <h1>Choose what runs the agent</h1>
    <p class="lead">The agent reads and acts in your tabs. It runs on the account you pick here, and you can change it any time.</p>
    <div class="options">
      ${option("anthropic", "Use my Anthropic key", "Claude · pay Anthropic per use")}
      ${setupChoice === "anthropic" ? keyform("anthropic", "sk-ant-…", "console.anthropic.com", "https://console.anthropic.com/settings/keys") : ""}
      ${option("openai", "Use my OpenAI key", "GPT · pay OpenAI per use")}
      ${setupChoice === "openai" ? keyform("openai", "sk-…", "platform.openai.com", "https://platform.openai.com/api-keys") : ""}
    </div>
    <div class="or">or</div>
    <button class="chatgpt-btn" data-act="${hints.chatgpt && !su.waiting ? "useChatGPT" : "signIn"}">${I.bubble}Continue with ChatGPT</button>
    ${chatgpt}
    ${su.error ? `<div class="setup-error" role="alert">${esc(su.error)}</div>` : ""}
    <div class="sent">
      <h4>What the agent sends to the provider you choose</h4>
      <ul>
        <li>${I.eye}<span>The pages you ask about, and your tabs and spaces</span></li>
        <li>${I.history}<span>Your history and bookmarks, when a task needs them</span></li>
        <li class="never">${I.shield}<span>Never your passwords, cookies or card details</span></li>
      </ul>
    </div>
    ${su.back ? `<div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeSetup">Back to the chat</button></div>` : ""}`;
  const box = $("#setup");
  if (box._html !== html) {
    const focused = document.activeElement?.name === "key" ? document.activeElement.value : null;
    box.innerHTML = html;
    box._html = html;
    const input = box.querySelector('input[name="key"]');
    if (input) {
      if (focused != null) input.value = focused;
      input.focus();
    }
  }
}

// ------------------------------------------------------------------ memory

function renderMemory() {
  const m = state.memory;
  const line = (file, n) =>
    `<div class="mem-line"><input class="mem-text" data-file="${esc(file)}" data-index="${n.index}" value="${esc(n.text)}" maxlength="200" spellcheck="true" aria-label="Note"><button class="mem-del" data-mem-del="${esc(file)}" data-index="${n.index}" title="Delete" aria-label="Delete “${esc(n.text)}”">${I.x}</button></div>`;
  const empty = !m.about.length && !m.sites.length;
  const about = m.about.length
    ? m.about.map((n) => line("user", n)).join("")
    : `<p class="mem-empty">Nothing yet.</p>`;
  const sites = m.sites
    .map((s) => {
      const open = openSites.has(s.host);
      const count = `${s.notes.length} ${s.notes.length === 1 ? "note" : "notes"}`;
      return `<div class="mem-site ${open ? "open" : ""}"><button class="mem-site-head" data-site="${esc(s.host)}" aria-expanded="${open}">${open ? I.chev : I.right}<span>${esc(s.host)} — ${count}</span></button>${open ? s.notes.map((n) => line(s.file, n)).join("") : ""}</div>`;
    })
    .join("");
  const html = `
    <h1>Memory</h1>
    <p class="lead">${empty
      ? "Nothing remembered yet. Tell the agent about yourself, or say “remember that …”, and it shows up here."
      : "Short notes the agent keeps from your chats. Change or delete any of them."}</p>
    ${empty ? "" : `<h4>About you</h4><div class="mem-group">${about}</div>`}
    ${m.sites.length ? `<h4>Sites</h4><div class="mem-group">${sites}</div>` : ""}
    <div class="mem-foot">
      <button class="mem-switch" role="switch" aria-checked="${m.enabled}" data-mem-enabled="${m.enabled ? "off" : "on"}"><span class="track"><span class="knob"></span></span><span>Remember things from chats</span></button>
      ${m.enabled ? "" : `<div class="fine">${I.shield}<span>Off: the agent doesn't read or add notes. “Remember that …” still works, and what's here stays until you forget it.</span></div>`}
      ${empty ? "" : `<button class="btn-quiet solo danger" data-act="forgetAll">Forget everything</button>`}
    </div>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="memoryClose">Back to the chat</button></div>`;
  const box = $("#memory");
  if (box._html === html) return;
  // Keep what the user is typing and where.
  const a = document.activeElement;
  const editing = a && a.classList.contains("mem-text") && box.contains(a) ? { file: a.dataset.file, index: a.dataset.index, value: a.value, start: a.selectionStart } : null;
  box.innerHTML = html;
  box._html = html;
  if (editing) {
    const el = [...box.querySelectorAll(".mem-text")].find((e) => e.dataset.file === editing.file && e.dataset.index === editing.index);
    if (el) {
      el.value = editing.value;
      el.focus();
      el.setSelectionRange(editing.start, editing.start);
    }
  }
}

// ------------------------------------------------------------------ site notes

// Site notes (05): the list, and a plain editor for one note. The host checks a note when it's
// saved; a refused save keeps the editor open with the reason.
function renderNotes() {
  const n = state.notes;
  if (noteWaiting && n.saved === noteWaiting) {
    noteEdit = null;
    noteWaiting = 0;
  }
  const failed = noteWaiting && n.failed === noteWaiting ? n.error : "";
  let html;
  if (noteEdit) {
    html = `<div class="notes-head"><h1>${noteEdit.name ? "Edit note" : "New note"}</h1></div>
      <p class="lead">A header (name, title, match: the addresses it's for), then short lines of advice. At most 4,000 characters.</p>
      <textarea class="note-text" spellcheck="false" aria-label="Note"></textarea>
      ${failed ? `<div class="setup-error error" role="alert">${esc(failed)}</div>` : ""}
      <div class="actions"><button type="button" class="btn-primary" data-note-save="1">Save</button><button type="button" class="btn-quiet" data-note-cancel="1">Cancel</button></div>`;
  } else {
    const kind = (x) => [x.builtIn ? "Built in" : x.copy ? "Your copy of a built-in" : "Yours", x.learned ? "learned" : "", x.on ? "On" : "Off"].filter(Boolean).join(" · ");
    const rows = n.list.map((x) => `<div class="note"><div class="t"><b>${esc(x.title)}</b><span>${esc(kind(x))}</span></div>
      <div class="note-actions"><button type="button" class="link" data-note-edit="${esc(x.name)}">Edit</button><button type="button" class="link" data-note-off="${esc(x.name)}">${x.on ? "Turn off" : "Turn on"}</button>${x.builtIn ? "" : `<button type="button" class="link" data-note-delete="${esc(x.name)}">${x.copy ? "Reset" : "Delete"}</button>`}</div></div>`);
    const errors = (n.errors || []).map((e) => `<li>${esc(e.file)}: ${esc(e.error)}</li>`).join("");
    html = `<div class="notes-head"><h1>Site notes</h1><button type="button" class="btn-quiet solo" data-act="closeNotes">Done</button></div>
      <p class="lead">Advice for a site, given to the agent the first time it works there in a chat.</p>
      <div class="note-list">${rows.join("")}</div>
      ${errors ? `<ul class="errors">${errors}</ul>` : ""}
      <div class="back-row"><button type="button" class="btn-quiet solo" data-note-new="1">${I.plus}New note</button></div>`;
  }
  const box = $("#notes");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
    const ta = box.querySelector("textarea");
    if (ta) {
      ta.value = noteEdit.text;
      ta.addEventListener("input", () => (noteEdit.text = ta.value));
      ta.focus();
    }
  }
}

/** A note was edited: blank deletes it, a change saves it. */
function memoryCommit(el) {
  const text = el.value.trim();
  const index = Number(el.dataset.index);
  if (!text) send("memoryDelete", { file: el.dataset.file, index });
  else if (text !== el.defaultValue.trim()) send("memoryEdit", { file: el.dataset.file, index, text });
}

function confirmForget(anchor) {
  openMenu(anchor, [
    { heading: "Forget everything the agent remembered? This can't be undone." },
    { label: "Forget everything", icon: I.x, run: () => send("memoryForgetAll") },
    { label: "Cancel", run: () => {} },
  ]);
}

function noteClick(d) {
  const n = state.notes;
  const find = (name) => n.list.find((x) => x.name === name);
  if (d.noteEdit) noteEdit = { name: d.noteEdit, text: find(d.noteEdit)?.text || "" };
  else if (d.noteNew) noteEdit = { name: "", text: n.template || "" };
  else if (d.noteCancel) {
    noteEdit = null;
    noteWaiting = 0;
  } else if (d.noteSave) {
    noteWaiting = ++noteSeq + Date.now();
    send("noteSave", { name: noteEdit.name, text: noteEdit.text, seq: noteWaiting });
    return;
  } else if (d.noteOff) send("noteOff", { name: d.noteOff, off: !!find(d.noteOff)?.on });
  else if (d.noteDelete) send("noteDelete", { name: d.noteDelete });
  render();
}

// ------------------------------------------------------------------ panel

function renderPanel() {
  const s = state;
  const setup = !!s.setup;
  // A question from a task in progress always shows, over the memory view and the notes.
  const memory = !setup && !!s.memory && !s.ask;
  const notes = !setup && !memory && !!s.notes && !s.ask;
  if (!notes) noteEdit = null;
  $("#title").textContent = setup ? "Agent" : memory ? "Memory" : s.chat.title || "Agent";
  $("#new-chat").disabled = s.phase !== "idle" || !s.chat.rows.length;
  $("#setup").hidden = !setup;
  $("#memory").hidden = !memory;
  $("#notes").hidden = !notes;
  $("#transcript").hidden = setup || memory || notes;
  $("#composer").hidden = setup || memory || notes;
  if (setup) return renderSetup();
  if (memory) return renderMemory();
  if (notes) return renderNotes();
  renderTranscript();

  const tab = s.current;
  const ctx = $("#ctx-row");
  ctx.hidden = !tab || !tab.url;
  if (tab && tab.url) {
    const html = `${favicon(tab)}<span>${esc(tab.title)}</span>`;
    if ($("#ctx")._html !== html) {
      $("#ctx").innerHTML = html;
      $("#ctx")._html = html;
    }
  }
  const busy = s.phase !== "idle";
  const input = $("#input");
  input.placeholder = busy ? "Add to the task while it works" : s.chat.rows.length ? "Ask a follow-up" : "Ask about this page, or tell the agent what to do";
  $("#stop").hidden = !busy;
  const handoff = s.ask && s.ask.kind === "handoff";
  $("#takeover").hidden = !busy || handoff;
  $("#takeover").textContent = s.paused ? "Hand back" : "Take over";
  $("#takeover").title = s.paused ? "Let the agent go on from the page as it is" : "Pause the agent and use its tab yourself";
  sendButtons();
  if (s.provider) {
    const html = `${mark(s.provider.id)}<b>${esc(s.provider.modelLabel)}</b>· ${esc(s.provider.account)}${I.chev.replace("<svg", '<svg class="chev"')}`;
    if ($("#model")._html !== html) {
      $("#model").innerHTML = html;
      $("#model")._html = html;
    }
  }
  if (s.draft && s.draftSeq !== lastDraftSeq) {
    lastDraftSeq = s.draftSeq;
    input.value = s.draft;
    fit();
  }
}

function fit() {
  const input = $("#input");
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 160)}px`;
  sendButtons();
}

/** Send shows once there's something to send; while the agent works, with its menu (Send now). */
function sendButtons() {
  if (!state) return;
  const text = $("#input").value.trim();
  const busy = state.phase !== "idle";
  $("#send").disabled = !text;
  $("#send").hidden = busy && !text;
  $("#send-more").hidden = !busy || !text;
}

/** Send: with the next request. Send now (while it works): changes course at once. */
function submit(now = false) {
  const input = $("#input");
  const text = input.value.trim();
  if (!text) return;
  send(now && state && state.phase !== "idle" ? "sendNow" : "send", { text });
  input.value = "";
  fit();
}

function sendMenu() {
  openMenu($("#send-more"), [
    { label: "Send", keys: MAC ? "↵" : "Enter", run: () => submit() },
    { label: "Send now", keys: MAC ? "⌘↵" : "Ctrl+Enter", run: () => submit(true) },
  ]);
  // Back to the composer once one is chosen.
  $("#menu").querySelectorAll(".mi").forEach((el) => el.addEventListener("click", () => $("#input").focus()));
}

// ------------------------------------------------------------------ dock

function renderDock() {
  const s = state;
  const tab = s.tab;
  const openChat = `<button class="dock-link" data-act="open">Open chat</button>`;
  const showMe = tab && !s.here ? `<button class="dock-link" data-act="showMe">Show me</button>` : "";
  const where = tab && !s.here ? `<span class="dock-where">${favicon(tab)}<span>${esc(tab.title)}</span></span>` : "";
  const stop = `<button class="stop" data-act="stop"><span class="sq"></span>Stop<kbd>Esc</kbd></button>`;
  let html;
  if (s.ask) {
    const eyebrow = tab && !s.here ? `Waiting on the ${esc(tab.title)} tab` : "The agent is waiting for you";
    // A hand-off card has its own Show me.
    const more = s.ask.kind === "handoff" ? "" : showMe;
    html = `<div class="dock asking" data-key="ask"><div class="eyebrow">${favicon(tab)}<span>${eyebrow}</span><span class="grow"></span>${more}${openChat}</div>${askHtml(s.ask)}</div>`;
  } else if (s.phase !== "idle" && s.paused) {
    const resume = `<button class="dock-link primary" data-act="resume">${resumeLabel(s.paused)}</button>`;
    html = `<div class="dock paused"><div class="dock-bar"><span class="node">${I.pause}</span><span class="dock-what">${esc(pausedText(s.paused))}</span>${where}<span class="vr"></span>${resume}${stop}${openChat}</div></div>`;
  } else if (s.phase !== "idle") {
    const step = s.step ? s.step[0].toUpperCase() + s.step.slice(1) : "Working";
    const takeOver = `<button class="dock-link" data-act="takeOver" title="Pause the agent and use its tab yourself">Take over</button>`;
    html = `<div class="dock"><div class="dock-bar"><span class="node busy">${I.spinner}</span><span class="dock-what shim">${esc(step)}</span>${where}<span class="vr"></span>${takeOver}${stop}${openChat}</div></div>`;
  } else {
    html = `<div class="dock"><div class="dock-bar"><span class="node ok">${I.check}</span><span class="dock-what">${esc(s.dockText || "Done.")}</span>${where}<span class="vr"></span>${showMe}${openChat}</div></div>`;
  }
  const dock = $("#dock");
  if (dock._html === html) return;
  dock._html = html;
  const t = document.createElement("template");
  t.innerHTML = html;
  const fresh = t.content.firstElementChild;
  dock.className = fresh.className;
  dock.innerHTML = fresh.innerHTML;
  requestAnimationFrame(reportSize);
}

/** Tell the host how big the dock wants to be: its own width (as if the window were wide
 *  enough), and its height at the width it really has. Again whenever the host resizes it. */
let lastSize = "";
function reportSize() {
  if (mode !== "dock") return;
  const dock = $("#dock");
  dock.classList.add("measure");
  const width = dock.offsetWidth;
  dock.classList.remove("measure");
  const height = dock.offsetHeight;
  const key = `${width}x${height}`;
  if (key === lastSize) return;
  lastSize = key;
  send("size", { width, height });
}
window.addEventListener("resize", () => requestAnimationFrame(reportSize));

// ------------------------------------------------------------------ menus

function openMenu(anchor, items) {
  const menu = $("#menu");
  menu.innerHTML = items
    .map((it) => {
      if (it === "-") return '<div class="ms"></div>';
      if (it.heading) return `<div class="mlabel">${esc(it.heading)}</div>`;
      const keys = it.keys ? `<kbd>${esc(it.keys)}</kbd>` : "";
      const mi = `<button class="mi" role="menuitem" ${it.disabled ? "disabled" : ""}><span class="tick">${it.on ? I.check : it.icon || ""}</span><span class="l">${esc(it.label)}</span>${keys}</button>`;
      if (!it.del) return mi;
      // A chat: open it, or delete it with the button at its end.
      return `<div class="mi-row">${mi}<button class="mi-del" data-del="${esc(it.delId)}" title="Delete" aria-label="Delete ${esc(it.label)}" ${it.disabled ? "disabled" : ""}>${I.x}</button></div>`;
    })
    .join("");
  const actions = items.filter((it) => it !== "-" && !it.heading);
  // An item may open another menu (More…, a confirmation): the document's handler mustn't see
  // the click, or it would close that one.
  menu.querySelectorAll(".mi").forEach((el, i) =>
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      closeMenu();
      actions[i].run();
    }),
  );
  const dels = actions.filter((it) => it.del);
  menu.querySelectorAll(".mi-del").forEach((el, i) =>
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      closeMenu();
      dels[i].del();
    }),
  );
  menu.hidden = false;
  const r = anchor.getBoundingClientRect();
  const m = menu.getBoundingClientRect();
  const below = r.bottom + 6 + m.height <= innerHeight;
  menu.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.width - 8))}px`;
  menu.style.top = `${below ? r.bottom + 6 : Math.max(8, r.top - 6 - m.height)}px`;
  menu.querySelector(".mi:not(:disabled)")?.focus();
}

function closeMenu() {
  $("#menu").hidden = true;
}

function modelMenu() {
  const s = state;
  const items = [{ heading: "Model" }];
  for (const m of s.models) items.push({ label: m.label, on: s.provider && m.id === s.provider.model, run: () => send("chooseModel", { model: m.id }) });
  if (s.effort) {
    items.push("-", { heading: "Effort" });
    for (const e of s.efforts) items.push({ label: e[0].toUpperCase() + e.slice(1), on: e === s.effort, run: () => send("effort", { effort: e }) });
  }
  items.push("-", { label: "Site notes", icon: I.read, run: () => send("notes") });
  items.push({ label: "Change what runs the agent", icon: I.swap, run: () => send("changeProvider") });
  openMenu($("#model"), items);
}

function chatsMenu() {
  const s = state;
  if (s.setup) return;
  const busy = s.phase !== "idle";
  const items = [{ label: "New chat", icon: I.plus, disabled: busy || !s.chat.rows.length, run: () => send("newChat") }];
  if (s.chat.rows.length) items.push({ label: "Delete this chat", icon: I.x, disabled: busy, run: () => send("deleteChat", { id: s.chat.id }) });
  const history = s.history || [];
  if (history.length) {
    items.push("-", { heading: "Earlier" });
    const shown = allChats ? history : history.slice(0, MENU_CHATS);
    for (const c of shown) {
      items.push({ label: c.title || "Untitled", disabled: busy, run: () => send("openChat", { id: c.id }), delId: c.id, del: () => send("deleteChat", { id: c.id }) });
    }
    if (shown.length < history.length) {
      items.push({ label: "More…", run: () => {
        allChats = true;
        chatsMenu();
      } });
    }
  }
  items.push("-", { label: "Memory", icon: I.note, run: () => send("memoryOpen") });
  if (s.keepChoices && s.keepChoices.length) {
    items.push("-", { heading: "Keep chats" });
    for (const k of s.keepChoices) items.push({ label: k.label, on: k.value === s.keepChats, run: () => send("keepChats", { keep: k.value }) });
    items.push({ label: "Delete all chats…", disabled: busy, run: confirmDeleteAll });
  }
  openMenu($("#chats"), items);
}

function confirmDeleteAll() {
  openMenu($("#chats"), [
    { heading: "Delete all chats? This can't be undone." },
    { label: "Delete all chats", icon: I.x, run: () => send("deleteAllChats") },
    { label: "Cancel", run: () => {} },
  ]);
}

// ------------------------------------------------------------------ events

function render() {
  if (!state) return;
  if (state.mode !== mode) {
    mode = state.mode;
    document.body.classList.toggle("dock-mode", mode === "dock");
    $("#panel").hidden = mode !== "panel";
    $("#dock").hidden = mode !== "dock";
  }
  if (mode === "dock") return renderDock();
  renderPanel();
  if (state.focus !== lastFocus) {
    lastFocus = state.focus;
    const target = state.setup ? $('#setup input[name="key"]') || $("#setup .option") : state.memory ? null : $("#input");
    target?.focus();
  }
}

host.addEventListener("message", (e) => {
  let msg = e.data;
  if (typeof msg === "string") {
    try {
      msg = JSON.parse(msg);
    } catch {
      return;
    }
  }
  if (msg && msg.type === "state") {
    state = msg;
    render();
  }
});

document.addEventListener("click", (e) => {
  const el = e.target.closest("button");
  if (!el) {
    if (!e.target.closest("#menu")) closeMenu();
    return;
  }
  if (!el.closest("#menu")) closeMenu();
  const d = el.dataset;
  if (d.approve) send("approve", { id: Number(el.closest("[data-ask]").dataset.ask), yes: d.approve === "yes" });
  else if (d.undo) send("undo", { id: Number(d.undo) });
  else if (d.memUndo) send("memoryUndo", { id: Number(d.memUndo) });
  else if (d.memDel) send("memoryDelete", { file: d.memDel, index: Number(d.index) });
  else if (d.memEnabled) send("memorySetEnabled", { on: d.memEnabled === "on" });
  else if (d.site) {
    openSites.has(d.site) ? openSites.delete(d.site) : openSites.add(d.site);
    render();
  } else if (d.act === "forgetAll") confirmForget(el);
  else if (d.show) {
    const id = Number(d.show);
    if (!shown.delete(id)) shown.add(id);
    render();
  }
  else if (d.fold) {
    const g = el.closest(".steps");
    const nowFolded = !g.classList.contains("folded");
    (nowFolded ? folded : unfolded).add(d.fold);
    (nowFolded ? unfolded : folded).delete(d.fold);
    render();
  } else if (d.link) {
    if (d.link === "#setup") send("changeProvider");
    else send("openLink", { url: d.link });
  } else if (d.choice) {
    setupChoice = setupChoice === d.choice ? "" : d.choice;
    render();
  } else if (d.use) send("useProvider", { provider: d.use });
  else if (d.forget) send("forget", { provider: d.forget });
  else if (d.act === "useChatGPT") send("useProvider", { provider: "chatgpt" });
  else if (d.noteEdit || d.noteNew || d.noteCancel || d.noteSave || d.noteOff || d.noteDelete) noteClick(d);
  else if (d.act) send(d.act);
});

document.addEventListener("submit", (e) => {
  e.preventDefault();
  const form = e.target;
  if (form.id === "composer") return submit();
  if (form.dataset.key) {
    const input = form.querySelector('input[name="key"]');
    const key = input.value.trim();
    if (!key) return;
    send("setup", { provider: form.dataset.key, key });
    input.value = "";
  }
});

// A memory note saves when the field loses focus or on Enter; Esc puts it back.
$("#memory").addEventListener("change", (e) => {
  if (e.target.classList.contains("mem-text")) memoryCommit(e.target);
});
$("#memory").addEventListener("keydown", (e) => {
  const el = e.target;
  if (!el.classList.contains("mem-text")) return;
  if (e.key === "Enter") {
    e.preventDefault();
    el.blur();
  } else if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    el.value = el.defaultValue;
    el.blur();
  }
});

$("#input").addEventListener("input", fit);
$("#input").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit(MAC ? e.metaKey : e.ctrlKey);
  }
});
$("#send-more").addEventListener("click", (e) => {
  e.stopPropagation();
  if ($("#menu").hidden) sendMenu();
  else closeMenu();
});
$("#takeover").addEventListener("click", () => send(state && state.paused ? "resume" : "takeOver"));
$("#model").addEventListener("click", (e) => {
  e.stopPropagation();
  if ($("#menu").hidden) modelMenu();
  else closeMenu();
});
$("#chats").addEventListener("click", (e) => {
  e.stopPropagation();
  if ($("#menu").hidden) {
    allChats = false;
    chatsMenu();
  } else closeMenu();
});
$("#new-chat").addEventListener("click", () => send("newChat"));
$("#close").addEventListener("click", () => send("close"));
$("#stop").addEventListener("click", () => send("stop"));

// Enter answers yes to a question on screen, Esc no (or closes a menu). Esc also stops the
// agent while it works (the host catches it everywhere else).
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("#menu").hidden) {
    e.preventDefault();
    closeMenu();
    return;
  }
  const ask = state && state.ask;
  const typing = e.target.closest?.("textarea, input");
  if (ask && e.key === "Enter" && !typing) {
    e.preventDefault();
    send("approve", { id: ask.id, yes: true });
  } else if (e.key === "Escape" && ask && ask.kind === "handoff") {
    // A hand-off has no "No": Esc stops, as it does while the agent works.
    e.preventDefault();
    send("stop");
  } else if (e.key === "Escape" && ask) {
    e.preventDefault();
    send("approve", { id: ask.id, yes: false });
  } else if (e.key === "Escape" && state && state.phase !== "idle") {
    e.preventDefault();
    send("stop");
  }
});

$("#new-chat").innerHTML = I.plus;
$("#new-chat").title = "New chat";
$("#close").innerHTML = I.x;
$("#close").title = `Close (${keyLabel("Ctrl+J")})`;
$("#chats").insertAdjacentHTML("beforeend", I.chev);
$("#send").innerHTML = I.up;
$("#send-more").innerHTML = I.chev;
send("ready");
