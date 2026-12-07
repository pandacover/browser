// The agent's page: the panel (beside the page in the last card) or the dock (a small card
// over the page while the agent works with the panel closed). The host decides which.
//
// The host sends {type:"state", mode:"panel"|"dock", setup, provider, models, effort, efforts,
// chat:{id, title, rows}, live:{text, note, tool}, phase:"idle"|"thinking"|"acting"|"asking",
// step, ask, tab, current, here, lastRun, dockText, history, draft, draftSeq, focus, keys,
// prompts:[{id, name, text}], attached:[{id, kind, label}], chips:{rowId: [{kind, label}]},
// historyAuto, historyTold, suggest:[prompt text] (the page button's suggested prompts)}.
// Rows: {id, kind:"user"|"text"|"note"|"notice"|"error"|"step", text, detail, state?, undo?, link?}.
// The composer's / and @ menus are ui/composer.js; it asks composerItems {kind, query, seq} and
// gets {type:"composerItems", seq, kind, items}.
//
// We send: ready | send {text, mentions?, history?} | stop | approve {id, yes} | undo {id} | setup {provider, key} |
// signIn | cancelSignIn | changeProvider | closeSetup | useProvider {provider} | forget {provider} |
// chooseModel {model} | effort {effort} | newChat | openChat {id} | close | open | showMe |
// openLink {url} | size {width, height} (dock) | focusPage | composerItems {kind, query, seq} |
// promptUsed {id} | promptSave {name, text} | promptEdit {id, name, text} | promptDelete {id} |
// promptImport {text} | historyAuto {on} | historyTold | detach {id}.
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
let historyOn = null; // the Recent history chip for this message (null: the setting decides)
let historyNote = false; // its one-line explanation is showing
let sheet = null; // {kind:"form", id?, focus} | {kind:"manage", paste}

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
  return `<div class="ask ${a.warn ? "warn" : ""}" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${a.warn ? I.warn : I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    ${a.url ? `<div class="url">${esc(a.url)}</div>` : ""}
    <div class="actions"><button class="btn-primary" data-approve="yes">${esc(a.yes)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button><button class="btn-quiet" data-approve="no">${esc(a.no)}<kbd>Esc</kbd></button></div>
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
    if (r.kind === "user") {
      const chips = (s.chips && s.chips[r.id]) || [];
      const chipHtml = chips.length ? `<div class="msg-chips">${chips.map((c) => `<span class="mchip" data-kind="${esc(c.kind)}">${esc(c.label)}</span>`).join("")}</div>` : "";
      blocks.push({ key, html: `<div class="msg-user-wrap"><div class="msg-user">${esc(r.text)}</div>${chipHtml}<button type="button" class="save-prompt" data-save="${r.id}">Save as prompt</button></div>` });
    }
    else if (r.kind === "text") blocks.push({ key, html: `<div class="msg-agent">${rich(r.text)}</div>` });
    else if (r.kind === "note") blocks.push({ key, html: `<div class="divider-note">${esc(r.text)}</div>` });
    else if (r.kind === "notice") blocks.push({ key, html: `<div class="notice">${I.shield}<span>${esc(r.text)}</span></div>` });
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

// ------------------------------------------------------------------ panel

function renderPanel() {
  const s = state;
  const setup = !!s.setup;
  $("#title").textContent = setup ? "Agent" : s.chat.title || "Agent";
  $("#new-chat").disabled = s.phase !== "idle" || !s.chat.rows.length;
  $("#setup").hidden = !setup;
  $("#transcript").hidden = setup;
  $("#composer").hidden = setup;
  if (setup) return renderSetup();
  renderTranscript();

  const tab = s.current;
  $("#ctx").hidden = !tab || !tab.url;
  if (tab && tab.url) {
    const html = `${favicon(tab)}<span>${esc(tab.title)}</span>`;
    if ($("#ctx")._html !== html) {
      $("#ctx").innerHTML = html;
      $("#ctx")._html = html;
    }
  }
  renderAttached();
  renderSuggest();
  renderHistoryChip();
  renderSheet();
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
    composer.setText(s.draft);
    fit();
  }
}

function fit() {
  const input = $("#input");
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 160)}px`;
  composer.paint();
  if (state) {
    $("#send").disabled = !input.value.trim();
    $("#send").hidden = state.phase !== "idle" && !input.value.trim();
  }
}

function submit() {
  const input = $("#input");
  const { text: raw, mentions } = composer.value();
  const text = raw.trim();
  if (!text) return;
  const extra = { text };
  if (mentions.length) extra.mentions = mentions;
  if (historyChipOn()) extra.history = true;
  send("send", extra);
  composer.clear();
  historyOn = null;
  historyNote = false;
  fit();
  if (state) renderHistoryChip();
}

// ------------------------------------------------------------------ context row: attached things, history

/** What the user started from on a page (a selection, a link…): chips with a remove button. */
function renderAttached() {
  const list = state.attached || [];
  const html = list.map((a) => `<span class="ctx attached-chip" data-kind="${esc(a.kind)}"><span>${esc(a.label)}</span><button type="button" class="ctx-x" data-detach="${a.id}" aria-label="Remove">${I.x}</button></span>`).join("");
  const box = $("#attached");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
}

/** The page button's suggested prompts: a click sends one, with what's attached. */
function renderSuggest() {
  const list = state.suggest || [];
  const html = list.map((t, i) => `<button type="button" class="sugg" data-suggest="${i}">${esc(t)}</button>`).join("");
  const box = $("#suggest");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
  box.hidden = !list.length;
}

const historyChipOn = () => (historyOn === null ? !!(state && state.historyAuto) : historyOn);

function renderHistoryChip() {
  const on = historyChipOn();
  const chip = $("#history-chip");
  const html = `${I.history}<span>Recent history</span>`;
  if (chip._html !== html) {
    chip.innerHTML = html;
    chip._html = html;
  }
  chip.setAttribute("aria-pressed", String(on));
  $("#history-note").hidden = !(on && historyNote);
}

// ------------------------------------------------------------------ saved prompts: the form and the list

function openPromptForm(p = {}) {
  closeMenu();
  sheet = { kind: "form", id: p.id || null, name: p.name || "", text: p.text || "", focus: p.focus || "name" };
  renderSheet(true);
}

function openManage() {
  closeMenu();
  sheet = { kind: "manage", paste: false, error: "" };
  renderSheet(true);
}

function closeSheet() {
  sheet = null;
  renderSheet();
  $("#input").focus();
}

function renderSheet(fresh = false) {
  const box = $("#sheet");
  box.hidden = !sheet;
  if (!sheet) {
    box._html = "";
    return;
  }
  let html;
  if (sheet.kind === "form") {
    html = `<form id="pform" class="pform">
      <h3>${sheet.id ? "Edit prompt" : "Save as prompt"}</h3>
      <label>Name<input name="name" maxlength="60" spellcheck="false" autocomplete="off"></label>
      <label>Text<textarea name="text" rows="6"></textarea></label>
      <p class="fine">Write <b>{something}</b> for a blank to fill in each time. Tab moves to the next one.</p>
      <div class="actions"><button type="button" class="btn-quiet solo" data-pact="cancel">Cancel</button><button type="submit" class="btn-primary solo">Save</button></div>
    </form>`;
  } else {
    const prompts = (state && state.prompts) || [];
    const rows = prompts.length
      ? prompts.map((p) => `<div class="prow" data-id="${esc(p.id)}"><div class="pt"><b>${esc(p.name)}</b><span>${esc(String(p.text).split("\n")[0])}</span></div><div class="pacts"><button type="button" data-pact="rename">Rename</button><button type="button" data-pact="edit">Edit</button><button type="button" data-pact="copy">Copy as text</button><button type="button" data-pact="delete">Delete</button></div></div>`).join("")
      : `<p class="pempty">No saved prompts yet. Hover a message you sent and choose Save as prompt, or type / and pick New prompt.</p>`;
    html = `<div class="pman">
      <header><h3>Saved prompts</h3><button type="button" class="tb" data-pact="close" aria-label="Close">${I.x}</button></header>
      <div class="plist">${rows}</div>
      <div class="ppaste">${sheet.paste
        ? `<textarea name="paste" rows="4" placeholder="/prompt Name&#10;What to do…" spellcheck="false"></textarea><div class="perr" role="alert">${esc(sheet.error)}</div><div class="actions"><button type="button" class="btn-quiet solo" data-pact="unpaste">Cancel</button><button type="button" class="btn-primary solo" data-pact="import">Add</button></div>`
        : `<button type="button" class="btn-quiet solo" data-pact="paste">Paste prompt</button>`}</div>
    </div>`;
  }
  if (!fresh && box._html === html) return;
  const keep = box.querySelector('textarea[name="paste"]')?.value;
  box.innerHTML = html;
  box._html = html;
  if (sheet.kind === "form") {
    const f = box.querySelector("#pform");
    f.name.value = sheet.name;
    f.text.value = sheet.text;
    if (fresh) (sheet.focus === "text" ? f.text : f.name).focus();
  } else if (sheet.paste) {
    const t = box.querySelector('textarea[name="paste"]');
    if (keep != null) t.value = keep;
    if (fresh) t.focus();
  }
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const t = document.createElement("textarea");
    t.value = text;
    document.body.append(t);
    t.select();
    const ok = document.execCommand("copy");
    t.remove();
    return ok;
  }
}

function promptAction(act, el) {
  const id = el.closest(".prow")?.dataset.id;
  const p = id && ((state && state.prompts) || []).find((x) => x.id === id);
  if (act === "cancel" || act === "close") return closeSheet();
  if (act === "paste") {
    sheet.paste = true;
    sheet.error = "";
    return renderSheet(true);
  }
  if (act === "unpaste") {
    sheet.paste = false;
    return renderSheet(true);
  }
  if (act === "import") {
    const t = $('#sheet textarea[name="paste"]');
    if (!Composer.promptFromText(t.value)) {
      sheet.error = "That isn't a copied prompt. It starts with /prompt and a name.";
      return renderSheet();
    }
    send("promptImport", { text: t.value.replace(/\r\n?/g, "\n") });
    sheet.paste = false;
    sheet.error = "";
    return renderSheet(true);
  }
  if (!p) return;
  if (act === "rename" || act === "edit") return openPromptForm({ id: p.id, name: p.name, text: p.text, focus: act === "edit" ? "text" : "name" });
  if (act === "delete") return send("promptDelete", { id: p.id });
  if (act === "copy") {
    copyText(Composer.promptToText(p.name, p.text)).then((ok) => {
      if (ok) {
        el.textContent = "Copied";
        setTimeout(() => (el.textContent = "Copy as text"), 1200);
      }
    });
  }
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
  items.push("-", { label: "Use recent history automatically", on: !!s.historyAuto, icon: I.history, run: () => send("historyAuto", { on: !s.historyAuto }) });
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
  } else if (msg && msg.type === "composerItems") {
    composer.receive(msg);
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
  else if (d.save) {
    const row = state.chat.rows.find((r) => r.id === Number(d.save));
    if (row) openPromptForm({ text: row.text });
  } else if (d.pact) promptAction(d.pact, el);
  else if (d.detach) send("detach", { id: Number(d.detach) });
  else if (d.suggest) {
    const text = (state.suggest || [])[Number(d.suggest)];
    if (text) {
      composer.setText(text);
      submit();
    }
  }
  else if (el.id === "history-chip") {
    historyOn = !historyChipOn();
    if (historyOn && !state.historyTold && !historyNote) {
      historyNote = true;
      send("historyTold");
    }
    renderHistoryChip();
  } else if (d.act) send(d.act);
});

document.addEventListener("submit", (e) => {
  e.preventDefault();
  const form = e.target;
  if (form.id === "composer") return submit();
  if (form.id === "pform") {
    const name = form.name.value.trim();
    const text = form.text.value.trim();
    if (!name) return form.name.focus();
    if (!text) return form.text.focus();
    if (sheet && sheet.id) send("promptEdit", { id: sheet.id, name, text });
    else send("promptSave", { name, text });
    return closeSheet();
  }
  if (form.dataset.key) {
    const input = form.querySelector('input[name="key"]');
    const key = input.value.trim();
    if (!key) return;
    send("setup", { provider: form.dataset.key, key });
    input.value = "";
  }
});

// Attached before the input's own listeners: while a menu is open it takes Enter, Tab, Esc
// and the arrows.
const composer = Composer.attach($("#input"), {
  post: send,
  placement: "above",
  anchor: $("#composer"),
  commands: [{ name: "new", label: "New chat", run: () => send("newChat") }],
  extras: [
    { label: "New prompt…", run: () => openPromptForm() },
    { label: "Manage prompts", run: () => openManage() },
  ],
  onChange: fit,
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
  if (e.key === "Escape" && sheet) {
    e.preventDefault();
    closeSheet();
    return;
  }
  if (sheet && e.target.closest?.("#sheet")) return;
  const ask = state && state.ask;
  const typing = e.target.closest?.("textarea, input");
  if (ask && e.key === "Enter" && !typing) {
    e.preventDefault();
    send("approve", { id: ask.id, yes: true });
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
send("ready");
