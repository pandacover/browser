// The agent's page: the panel (beside the page in the last card) or the dock (a small card
// over the page while the agent works with the panel closed). The host decides which.
//
// The host sends {type:"state", mode:"panel"|"dock", setup, provider, models, effort, efforts,
// chat:{id, title, rows}, live:{text, note, tool}, phase:"idle"|"thinking"|"acting"|"asking",
// step, ask, tab, current, here, lastRun, dockText, history, draft, draftSeq, focus, keys,
// sites:[{site, level}], switches:{history, navigate, act}, siteError,
// mcp:{servers:[{id, name, kind:"remote"|"local"|"google", url|command, args, envNames, enabled, askEveryTime,
// disabledTools, status:"idle"|"connecting"|"ready"|"signin"|"signingIn"|"failed"|"off", error,
// toolCount, tools:[{name, title, on, readOnly, destructive}], skipped,
// google?:{clientSet, connected, account, granted:["Gmail"|"Calendar"]}}], error, changed}}.
// Rows: {id, kind:"user"|"text"|"note"|"notice"|"error"|"step", text, detail, state?, undo?, link?}.
// A question: {id, title, body, buttons:[{answer, label}], no, more:{answer, label}|null, warn, url, tab}.
//
// We send: ready | send {text} | stop | approve {id, answer:"once"|"task"|"always"|"never"|"no"} |
// undo {id} | setup {provider, key} | signIn | cancelSignIn | changeProvider | closeSetup |
// useProvider {provider} | forget {provider} | chooseModel {model} | effort {effort} | newChat |
// openChat {id} | close | open | showMe | openLink {url} | size {width, height} (dock) | focusPage |
// setSite {site, level:"act"|"read"|"blocked"|null} | setSwitch {name, on} | mcpRefresh |
// mcpAdd {kind:"remote", url, name, token} | mcpAdd {kind:"local", command, args, env, name} |
// mcpSet {id, enabled} | mcpSet {id, askEveryTime} | mcpTool {id, tool, on} | mcpRemove {id} |
// mcpSignIn {id} | mcpSignOut {id} | googleSetup {clientId, clientSecret}. Tokens, environment
// values and the Google client secret go to the host once, which keeps them in the credential
// store; they never come back.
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
  read: '<svg viewBox="0 0 16 16"><path d="M3.75 2.75h5.5l3 3v7.5h-8.5zM9.25 2.75v3h3M6 8.5h4M6 10.75h2.75"/></svg>',
  plug: '<svg viewBox="0 0 16 16"><path d="M6 2.25v3M10 2.25v3M4.25 5.25h7.5v2.5a3.75 3.75 0 0 1-7.5 0zM8 11.5v2.25"/></svg>',
  dots: '<svg viewBox="0 0 16 16"><path d="M3.5 8h.01M8 8h.01M12.5 8h.01" stroke-width="2.4"/></svg>',
};

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const keyLabel = (k) => (MAC ? k.replace("Ctrl+", "⌘") : k);

let state = null;
let mode = "";
let lastDraftSeq = 0;
let lastFocus = 0;
let unfolded = new Set(); // step groups the user opened
let folded = new Set(); // ...or closed
let setupChoice = ""; // which key form is open
let sitesView = false; // Site permissions is open
let siteSent = false; // a typed site went to the host; its answer clears the field (or says why not)
let toolsView = false; // Tools and connections is open
let addKind = ""; // which add form is open: "remote" | "local" | ""
let serverSent = false; // a new server went to the host; its answer closes the form (or says why not)
let openServer = ""; // the server whose tools are listed
let googleSetup = false; // Google's client setup is open
let googleSent = false; // a Google client went to the host; its answer closes the setup (or says why not)
let lastAsk = 0;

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

const STEP_ICON = { run: I.spinner, done: I.check, fail: I.warn, declined: I.x };

function stepHtml(r) {
  const undo = r.undo ? `<button class="undo" data-undo="${r.id}">Undo</button>` : "";
  const detail = r.detail ? `<small>${esc(r.detail)}</small>` : "";
  return `<div class="step ${esc(r.state)}"><span class="node">${STEP_ICON[r.state] || I.check}</span><span class="what"><span>${esc(r.text)}</span>${detail}</span>${undo}</div>`;
}

function askHtml(a) {
  if (!a) return "";
  // The first answer is Enter's; Esc is no. A site question also has "Never" under More.
  const answers = (a.buttons || [])
    .map((b, i) => (i === 0
      ? `<button class="btn-primary" data-answer="${esc(b.answer)}">${esc(b.label)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button>`
      : `<button class="btn-quiet" data-answer="${esc(b.answer)}">${esc(b.label)}</button>`))
    .join("");
  const more = a.more
    ? `<details class="more"><summary>More</summary><button class="btn-quiet danger" data-answer="${esc(a.more.answer)}">${esc(a.more.label)}</button></details>`
    : "";
  return `<div class="ask ${a.warn ? "warn" : ""}" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${a.warn ? I.warn : I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    ${a.url ? `<div class="url">${esc(a.url)}</div>` : ""}
    <div class="actions">${answers}<button class="btn-quiet" data-answer="no">${esc(a.no)}<kbd>Esc</kbd></button></div>
    ${more}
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
    else if (r.kind === "note") blocks.push({ key, html: `<div class="divider-note">${esc(r.text)}</div>` });
    else if (r.kind === "notice" && r.link) {
      blocks.push({ key, html: `<div class="notice offer">${I.plug}<span>${esc(r.text)} <button type="button" class="link" data-link="${esc(r.link.url)}">${esc(r.link.label)}</button></span></div>` });
    } else if (r.kind === "notice") blocks.push({ key, html: `<div class="notice">${I.shield}<span>${esc(r.text)}</span></div>` });
    else if (r.kind === "error") {
      const link = r.link ? `<button class="link" data-link="${esc(r.link.url)}">${esc(r.link.label)}</button>` : "";
      blocks.push({ key, html: `<div class="msg-error">${I.warn}<div class="body">${esc(r.text)}${link ? `<br>${link}` : ""}</div></div>` });
    }
  }
  if (s.ask) blocks.push({ key: `ask${s.ask.id}`, html: askHtml(s.ask) });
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

// ------------------------------------------------------------------ site permissions

const LEVELS = [["act", "Can act"], ["read", "Read only"], ["blocked", "No access"]];
const SWITCHES = [["history", "Search my history and archive"], ["navigate", "Open sites I didn't name"], ["act", "Click and type on pages"]];

function levelSelect(value, attrs) {
  return `<select ${attrs}>${LEVELS.map(([v, l]) => `<option value="${v}"${v === value ? " selected" : ""}>${l}</option>`).join("")}</select>`;
}

function renderSites() {
  const s = state;
  const box = $("#sites");
  if (!box._built) {
    box.innerHTML = `
      <h4>Sites</h4>
      <div id="site-list" class="site-list"></div>
      <form id="site-form" class="site-add" autocomplete="off">
        <input id="site-input" name="site" placeholder="example.com" spellcheck="false" aria-label="Add a site">
        ${levelSelect("blocked", 'id="site-level" aria-label="Its level"')}
        <button id="site-add" class="btn-quiet solo">Add</button>
      </form>
      <div id="site-error-box"></div>
      <h4>The agent may</h4>
      <div class="switches">${SWITCHES.map(([n, l]) => `<label class="switch"><input type="checkbox" name="${n}"><span>${l}</span></label>`).join("")}</div>
      <p class="sites-note">Sites not listed: the agent asks before clicking or typing, and can read them.</p>
      <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeSites">Back to the chat</button></div>`;
    box._built = true;
  }
  const list = s.sites || [];
  const rows = list.length
    ? list.map((r) => `<div class="site-row" data-site="${esc(r.site)}"><span class="site-name">${esc(r.site)}</span>${levelSelect(r.level, `aria-label="Level for ${esc(r.site)}"`)}<button type="button" class="remove" data-remove="${esc(r.site)}" aria-label="Remove ${esc(r.site)}" title="Remove: ask again">${I.x}</button></div>`).join("")
    : `<p class="sites-empty">No sites yet. The agent asks the first time it wants to click or type on one.</p>`;
  const listBox = $("#site-list");
  if (listBox._html !== rows) {
    listBox.innerHTML = rows;
    listBox._html = rows;
  }
  const err = s.siteError ? `<div class="setup-error site-error" role="alert">${esc(s.siteError)}</div>` : "";
  const errBox = $("#site-error-box");
  if (errBox._html !== err) {
    errBox.innerHTML = err;
    errBox._html = err;
  }
  if (siteSent && !s.siteError) $("#site-input").value = "";
  siteSent = false;
  for (const [n] of SWITCHES) box.querySelector(`input[name="${n}"]`).checked = !!(s.switches && s.switches[n]);
}

function closeSites() {
  sitesView = false;
  render();
  $("#input")?.focus();
}

// ------------------------------------------------------------------ tools and connections

const STATUS = {
  idle: "Not connected yet",
  connecting: "Connecting…",
  signin: "Needs sign-in",
  signingIn: "Signing in…",
  off: "Off",
};

function serverStatus(v) {
  if (v.kind === "google") {
    const g = v.google || {};
    if (!g.connected) return v.status === "signingIn" ? "Signing in…" : "Gmail and Calendar · Not connected";
    if (v.status === "ready" || v.status === "off") {
      const who = `Connected as ${g.account || "your account"} · ${(g.granted || []).join(", ")}`;
      return v.status === "off" ? `${who} · Off` : who;
    }
  }
  if (v.status === "ready") return `Connected · ${v.toolCount} ${v.toolCount === 1 ? "tool" : "tools"}`;
  if (v.status === "failed") return `Failed: ${v.error}`;
  return STATUS[v.status] || "";
}

function serverRow(v) {
  const open = openServer === v.id;
  const tools = open
    ? `<div class="mcp-tools">${v.tools.map((t) => `<label class="switch"><input type="checkbox" data-mcp-tool="${esc(t.name)}"${t.on ? " checked" : ""}><span>${esc(t.title)}</span>${t.readOnly ? '<small>reads only</small>' : t.destructive ? '<small class="warn">can delete</small>' : ""}</label>`).join("") || '<p class="sites-empty">No tools listed yet.</p>'}
        <label class="switch ask-every"><input type="checkbox" data-mcp-every${v.askEveryTime ? " checked" : ""}><span>Ask before every tool</span></label></div>`
    : "";
  const google = v.kind === "google" ? v.google || {} : null;
  // Google: Connect until it's connected (or when its sign-in ended); its switch once it is.
  const connect = google && (!google.connected || v.status === "signin") && v.status !== "signingIn";
  const signIn = connect
    ? `<button type="button" class="btn-quiet solo small" data-google-connect>Connect</button>`
    : v.status === "signin" && !google ? `<button type="button" class="btn-quiet solo small" data-mcp-signin="${esc(v.id)}">Sign in</button>` : "";
  const toggle = google && !google.connected ? "" : `<label class="mcp-on" title="${v.enabled ? "Turn off" : "Turn on"}"><input type="checkbox" data-mcp-on${v.enabled ? " checked" : ""} aria-label="Use ${esc(v.name)}"></label>`;
  const dot = google && !google.connected ? "idle" : v.status;
  return `<div class="mcp-server${google ? " google" : ""}" data-server="${esc(v.id)}">
      <div class="site-row mcp-row"><span class="mcp-dot ${esc(dot)}"></span><span class="mcp-text"><span class="site-name">${esc(v.name)}</span><small class="mcp-status">${esc(serverStatus(v))}</small></span>${signIn}
        ${toggle}
        <button type="button" class="remove" data-mcp-more="${esc(v.id)}" aria-label="More for ${esc(v.name)}" title="More">${I.dots}</button></div>${tools}</div>`;
}

function renderTools() {
  const s = state;
  const m = s.mcp || { servers: [], error: "", changed: false };
  const box = $("#tools");
  if (!box._built) {
    box.innerHTML = `
      <h4>Servers</h4>
      <div id="mcp-list" class="site-list"></div>
      <div id="mcp-note-box"></div>
      <form id="google-setup" class="mcp-form google-setup" autocomplete="off" hidden>
        <p class="setup-intro">Gmail and Calendar connect through your own Google Cloud project, so your mail goes only between this computer and Google.</p>
        <ol>
          <li>In Google Cloud, make a project and turn on the <button type="button" class="link" data-link="https://console.cloud.google.com/apis/library/gmail.googleapis.com">Gmail API</button> and the <button type="button" class="link" data-link="https://console.cloud.google.com/apis/library/calendar-json.googleapis.com">Google Calendar API</button>.</li>
          <li>On <button type="button" class="link" data-link="https://console.cloud.google.com/auth/audience">Audience</button>, publish the app (In production). On <button type="button" class="link" data-link="https://console.cloud.google.com/auth/clients">Clients</button>, create a client of type Desktop app.</li>
          <li>Copy its client ID and client secret here.</li>
        </ol>
        <input name="clientId" placeholder="Client ID (….apps.googleusercontent.com)" spellcheck="false" aria-label="Client ID">
        <input name="clientSecret" type="password" placeholder="Client secret" aria-label="Client secret">
        <p class="mcp-warn">Google will say the app isn't verified: it's your own app, so continue.</p>
        <button class="btn-primary solo">Connect</button>
      </form>
      <h4>Add a server</h4>
      <div class="mcp-kinds">
        <button type="button" class="btn-quiet solo" data-add-kind="remote">Remote server</button>
        <button type="button" class="btn-quiet solo" data-add-kind="local">Local command</button>
      </div>
      <form id="mcp-remote" class="mcp-form" autocomplete="off" hidden>
        <input name="url" placeholder="https://example.com/mcp" spellcheck="false" aria-label="Server address">
        <input name="name" placeholder="Name (optional)" spellcheck="false" aria-label="Name">
        <input name="token" type="password" placeholder="Token (optional)" aria-label="Token">
        <button class="btn-primary solo">Connect</button>
      </form>
      <form id="mcp-local" class="mcp-form" autocomplete="off" hidden>
        <input name="command" placeholder="Command, like npx" spellcheck="false" aria-label="Command">
        <input name="args" placeholder="Arguments" spellcheck="false" aria-label="Arguments">
        <textarea name="env" rows="2" placeholder="Environment values, one NAME=value per line" spellcheck="false" aria-label="Environment values"></textarea>
        <input name="name" placeholder="Name (optional)" spellcheck="false" aria-label="Name">
        <p class="mcp-warn">This program runs on your computer with your permissions. Only add commands you trust.</p>
        <button class="btn-primary solo">Add</button>
      </form>
      <div id="mcp-error-box"></div>
      <p class="sites-note">Tools that only read run on their own. Anything else asks first, once per chat; tools a server says can delete ask every time.</p>
      <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeTools">Back to the chat</button></div>`;
    box._built = true;
  }
  const rows = m.servers.length ? m.servers.map(serverRow).join("") : '<p class="sites-empty">No servers yet. Add one to give the agent its tools.</p>';
  const list = $("#mcp-list");
  if (list._html !== rows) {
    list.innerHTML = rows;
    list._html = rows;
  }
  const note = m.changed ? `<div class="notice mcp-changed">New tools apply to your next chat. <button type="button" class="link" data-act="newChat">New chat</button></div>` : "";
  if ($("#mcp-note-box")._html !== note) {
    $("#mcp-note-box").innerHTML = note;
    $("#mcp-note-box")._html = note;
  }
  const err = m.error ? `<div class="setup-error site-error" role="alert">${esc(m.error)}</div>` : "";
  if ($("#mcp-error-box")._html !== err) {
    $("#mcp-error-box").innerHTML = err;
    $("#mcp-error-box")._html = err;
  }
  if (serverSent && !m.error) {
    for (const f of ["#mcp-remote", "#mcp-local"]) $(f).reset();
    addKind = "";
  }
  serverSent = false;
  if (googleSent && !m.error) {
    $("#google-setup").reset();
    googleSetup = false;
  }
  googleSent = false;
  $("#google-setup").hidden = !googleSetup;
  $("#mcp-remote").hidden = addKind !== "remote";
  $("#mcp-local").hidden = addKind !== "local";
  box.querySelectorAll("[data-add-kind]").forEach((b) => b.classList.toggle("on", b.dataset.addKind === addKind));
}

function openTools() {
  toolsView = true;
  sitesView = false;
  send("mcpRefresh");
  render();
}

function closeTools() {
  toolsView = false;
  googleSetup = false;
  render();
  $("#input")?.focus();
}

function googleServer() {
  return ((state.mcp && state.mcp.servers) || []).find((x) => x.kind === "google");
}

// Connect Google: its setup first if there's no client yet.
function connectGoogle() {
  const g = googleServer();
  if (g && g.google && g.google.clientSet) send("mcpSignIn", { id: g.id });
  else showGoogleSetup();
}

function showGoogleSetup() {
  googleSetup = true;
  render();
  $('#google-setup input[name="clientId"]')?.focus();
}

function serverMenu(id, anchor) {
  const v = ((state.mcp && state.mcp.servers) || []).find((x) => x.id === id);
  if (!v) return;
  const items = [];
  if (v.kind !== "google" || (v.google && v.google.connected)) {
    items.push({ label: openServer === id ? "Hide tools" : "Tools", run: () => {
      openServer = openServer === id ? "" : id;
      render();
    } });
  }
  if (v.kind === "google") {
    items.push({ label: v.google && v.google.clientSet ? "Change OAuth client…" : "Set up…", run: showGoogleSetup });
    if (v.google && v.google.connected) items.push("-", { label: "Disconnect", run: () => send("mcpSignOut", { id }) });
    openMenu(anchor, items);
    return;
  }
  if (v.kind === "remote") {
    items.push({ label: "Sign in", run: () => send("mcpSignIn", { id }) });
    items.push({ label: "Sign out", run: () => send("mcpSignOut", { id }) });
  }
  items.push("-", { label: "Remove", run: () => send("mcpRemove", { id }) });
  openMenu(anchor, items);
}

// ------------------------------------------------------------------ panel

function renderPanel() {
  const s = state;
  const setup = !!s.setup;
  // A new question needs the transcript.
  if (s.ask && s.ask.id !== lastAsk) sitesView = toolsView = false;
  lastAsk = s.ask ? s.ask.id : 0;
  const sites = !setup && sitesView;
  const tools = !setup && toolsView;
  $("#title").textContent = setup ? "Agent" : sites ? "Site permissions" : tools ? "Tools and connections" : s.chat.title || "Agent";
  $("#new-chat").disabled = s.phase !== "idle" || !s.chat.rows.length;
  $("#setup").hidden = !setup;
  $("#sites").hidden = !sites;
  $("#tools").hidden = !tools;
  $("#transcript").hidden = setup || sites || tools;
  $("#composer").hidden = setup || sites || tools;
  if (setup) return renderSetup();
  if (sites) return renderSites();
  if (tools) return renderTools();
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
  $("#send").hidden = busy && !input.value.trim();
  $("#send").disabled = !input.value.trim();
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
  if (state) {
    $("#send").disabled = !input.value.trim();
    $("#send").hidden = state.phase !== "idle" && !input.value.trim();
  }
}

function submit() {
  const input = $("#input");
  const text = input.value.trim();
  if (!text) return;
  send("send", { text });
  input.value = "";
  fit();
}

// ------------------------------------------------------------------ dock

function renderDock() {
  const s = state;
  const tab = s.tab;
  const openChat = `<button class="dock-link" data-act="open">Open chat</button>`;
  const showMe = tab && !s.here ? `<button class="dock-link" data-act="showMe">Show me</button>` : "";
  const where = tab && !s.here ? `<span class="dock-where">${favicon(tab)}<span>${esc(tab.title)}</span></span>` : "";
  let html;
  if (s.ask) {
    const eyebrow = tab && !s.here ? `Waiting on the ${esc(tab.title)} tab` : "The agent is waiting for you";
    html = `<div class="dock asking" data-key="ask"><div class="eyebrow">${favicon(tab)}<span>${eyebrow}</span><span class="grow"></span>${showMe}${openChat}</div>${askHtml(s.ask)}</div>`;
  } else if (s.phase !== "idle") {
    const step = s.step ? s.step[0].toUpperCase() + s.step.slice(1) : "Working";
    html = `<div class="dock"><div class="dock-bar"><span class="node busy">${I.spinner}</span><span class="dock-what shim">${esc(step)}</span>${where}<span class="vr"></span><button class="stop" data-act="stop"><span class="sq"></span>Stop<kbd>Esc</kbd></button>${openChat}</div></div>`;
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
      return `<button class="mi" role="menuitem" ${it.disabled ? "disabled" : ""}><span class="tick">${it.on ? I.check : it.icon || ""}</span><span class="l">${esc(it.label)}</span></button>`;
    })
    .join("");
  const actions = items.filter((it) => it !== "-" && !it.heading);
  menu.querySelectorAll(".mi").forEach((el, i) =>
    el.addEventListener("click", () => {
      closeMenu();
      actions[i].run();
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
  items.push("-", { label: "Site permissions…", icon: I.shield, run: () => {
    sitesView = true;
    toolsView = false;
    render();
  } });
  items.push({ label: "Tools and connections…", icon: I.plug, run: openTools });
  items.push({ label: "Change what runs the agent", icon: I.swap, run: () => send("changeProvider") });
  openMenu($("#model"), items);
}

function chatsMenu() {
  const s = state;
  if (s.setup) return;
  const busy = s.phase !== "idle";
  const items = [{ label: "New chat", icon: I.plus, disabled: busy || !s.chat.rows.length, run: () => send("newChat") }];
  if (s.history.length) {
    items.push("-", { heading: "Earlier" });
    for (const c of s.history) items.push({ label: c.title || "Untitled", disabled: busy, run: () => send("openChat", { id: c.id }) });
  }
  openMenu($("#chats"), items);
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
    const target = state.setup ? $('#setup input[name="key"]') || $("#setup .option") : $("#input");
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
  if (d.answer) send("approve", { id: Number(el.closest("[data-ask]").dataset.ask), answer: d.answer });
  else if (d.remove) send("setSite", { site: d.remove, level: null });
  else if (d.act === "closeSites") closeSites();
  else if (d.act === "closeTools") closeTools();
  else if (d.addKind) {
    addKind = addKind === d.addKind ? "" : d.addKind;
    render();
    if (addKind) $(`#mcp-${addKind} input`).focus();
  } else if (d.mcpSignin) send("mcpSignIn", { id: d.mcpSignin });
  else if ("googleConnect" in d) connectGoogle();
  else if (d.mcpMore) {
    e.stopPropagation();
    serverMenu(d.mcpMore, el);
  }
  else if (d.undo) send("undo", { id: Number(d.undo) });
  else if (d.fold) {
    const g = el.closest(".steps");
    const nowFolded = !g.classList.contains("folded");
    (nowFolded ? folded : unfolded).add(d.fold);
    (nowFolded ? unfolded : folded).delete(d.fold);
    render();
  } else if (d.link) {
    if (d.link === "#setup") send("changeProvider");
    else if (d.link === "#google") {
      openTools();
      const g = googleServer();
      if (!(g && g.google && g.google.clientSet)) showGoogleSetup();
    } else send("openLink", { url: d.link });
  } else if (d.choice) {
    setupChoice = setupChoice === d.choice ? "" : d.choice;
    render();
  } else if (d.use) send("useProvider", { provider: d.use });
  else if (d.forget) send("forget", { provider: d.forget });
  else if (d.act === "useChatGPT") send("useProvider", { provider: "chatgpt" });
  else if (d.act) send(d.act);
});

document.addEventListener("submit", (e) => {
  e.preventDefault();
  const form = e.target;
  if (form.id === "composer") return submit();
  if (form.id === "mcp-remote" || form.id === "mcp-local") {
    const f = Object.fromEntries(new FormData(form));
    const kind = form.id === "mcp-remote" ? "remote" : "local";
    if (kind === "remote" ? !f.url.trim() : !f.command.trim()) return;
    serverSent = true;
    send("mcpAdd", { kind, ...f });
    return;
  }
  if (form.id === "google-setup") {
    const f = Object.fromEntries(new FormData(form));
    if (!f.clientId.trim() || !f.clientSecret.trim()) return;
    googleSent = true;
    send("googleSetup", { clientId: f.clientId, clientSecret: f.clientSecret });
    return;
  }
  if (form.id === "site-form") {
    const site = $("#site-input").value.trim();
    if (!site) return;
    siteSent = true;
    send("setSite", { site, level: $("#site-level").value });
    return;
  }
  if (form.dataset.key) {
    const input = form.querySelector('input[name="key"]');
    const key = input.value.trim();
    if (!key) return;
    send("setup", { provider: form.dataset.key, key });
    input.value = "";
  }
});

document.addEventListener("change", (e) => {
  const el = e.target;
  const row = el.closest(".site-row");
  const server = el.closest(".mcp-server")?.dataset.server;
  if (server && "mcpOn" in el.dataset) send("mcpSet", { id: server, enabled: el.checked });
  else if (server && "mcpEvery" in el.dataset) send("mcpSet", { id: server, askEveryTime: el.checked });
  else if (server && el.dataset.mcpTool) send("mcpTool", { id: server, tool: el.dataset.mcpTool, on: el.checked });
  else if (row && el.tagName === "SELECT") send("setSite", { site: row.dataset.site, level: el.value });
  else if (el.closest(".switches") && el.type === "checkbox") send("setSwitch", { name: el.name, on: el.checked });
});

$("#input").addEventListener("input", fit);
$("#input").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit();
  }
});
$("#model").addEventListener("click", (e) => {
  e.stopPropagation();
  if ($("#menu").hidden) modelMenu();
  else closeMenu();
});
$("#chats").addEventListener("click", (e) => {
  e.stopPropagation();
  if ($("#menu").hidden) chatsMenu();
  else closeMenu();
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
  if (ask && e.key === "Enter" && !typing && ask.buttons && ask.buttons.length) {
    e.preventDefault();
    send("approve", { id: ask.id, answer: ask.buttons[0].answer });
  } else if (e.key === "Escape" && ask) {
    e.preventDefault();
    send("approve", { id: ask.id, answer: "no" });
  } else if (e.key === "Escape" && sitesView && mode === "panel") {
    e.preventDefault();
    closeSites();
  } else if (e.key === "Escape" && toolsView && mode === "panel") {
    e.preventDefault();
    closeTools();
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
send("ready");
