// The agent's page: the panel (beside the page in the last card) or the dock (a small card
// over the page while the agent works with the panel closed). The host decides which.
//
// The host sends {type:"state", mode:"panel"|"dock", setup, provider, models, effort, efforts,
// chat:{id, title, rows}, live:{text, note, tool}, phase:"idle"|"thinking"|"acting"|"asking",
// step, paused:null|{by:"input"|"takeover", long}, ask:{kind:"ask"|"handoff", ...}, tab, current,
// here, lastRun, dockText, history, keepChats, keepChoices, draft, draftSeq, focus, keys, memory,
// notes, sites, switches, siteError, mcp, files, folders, prompts:[{id, name, text}],
// attached:[{id, kind, label}], chips:{rowId: [{kind, label}]}, historyAuto, historyTold,
// suggest:[prompt text] (the page button's suggested prompts), task:{id, background, startedBg, canBackground,
// routine (the routine whose chat this is)|null},
// tasks:[{id, title, state:"run"|"needs"|"paused"|"done"|"stopped"|"failed"|"waiting", step,
// tab:{title, favicon, host}|null, ended (seconds ago)|null, background, focused,
// origin:"user"|"routine", unattended}], tasksSeq, others (dock: how many other tasks run), vault,
// routines (19):{list:[{id, name, prompt, schedule, report:"changes"|"every", provider, model,
// paused, chat, attention:{question, since}|null, last, when, next, lastLabel, running, trigger}],
// pausedAll, atLogin, max, minMinutes, error, saved (how many saves went through)}.
// A schedule: {kind:"once", at:"2026-12-08T09:00"} | {kind:"every", minutes} | {kind:"daily"|
// "weekdays", at:"09:00"} | {kind:"weekly", days:[1-7, Monday first], at} | {kind:"trigger",
// trigger:{kind:"page", url, watch, minutes}}.
// Every state is about one task (spec 08): the one the panel shows, or in the dock the most
// urgent one. tasks lists every task of this run; history is saved chats that aren't in it.
// history: saved chats, newest first; keepChoices: [{value, label}].
// memory, only while the memory view is open: {enabled, about:[{index, text}],
// sites:[{host, file, notes:[{index, text}]}]}.
// notes, only while Settings' site notes are open: {list:[{name, title, builtIn, copy, learned,
// on, matches, text}], errors:[{file, error}], template, saved, failed, error}.
// sites:[{site, level}], switches:{history, navigate, act}, siteError,
// mcp:{servers:[{id, name, kind:"remote"|"local"|"google", url|command, args, envNames, enabled, askEveryTime,
// disabledTools, status:"idle"|"connecting"|"ready"|"signin"|"signingIn"|"failed"|"off", error,
// toolCount, tools:[{name, title, on, readOnly, destructive}], skipped,
// google?:{clientSet, connected, account, granted:["Gmail"|"Calendar"]}}], error, changed}.
// files:[{id, name, path, kind:"output"|"download", open}], folders:[{name, path}].
// vault, only while Sign-ins is open: {entries:[{id, site, username (a card's label), kind:"login"|"card",
// policy:"ask"|"task"|"always"|"never", totp, lapsed, used}], activity:null|[{when, site, account, task,
// what:"sign-in"|"code"|"card", outcome:"filled"|"refused"|"declined", why}], error, notice,
// verifying: the entry waiting for Windows Hello or Touch ID|null, verifier: its name}.
// Rows: {id, kind:"user"|"text"|"note"|"notice"|"error"|"step"|"resume"|"memory"|"file"|"proposal"|
// "quiet", text, detail, state?, undo?, link?, memoryId?, undone?, file?, routine?}. A file row (a
// file the agent saved or downloaded) is a chip with its steps. A proposal is a routine the agent
// proposed (text: its name, detail: the draft as JSON with "when", state:"open"|"created"|
// "cancelled"); a quiet row is a routine's run that found nothing new, folded (detail: its steps).
// A question: {id, title, body, buttons:[{answer, label}], no, more:{answer, label}|null, warn, url, tab,
// note?, verifying?}: a sign-in question's note (why Windows Hello didn't allow it) and, while
// Windows Hello or Touch ID is asking, its name (the answers wait; No still works).
// separateSignIn: profiles (16) are on, so Send offers "Run with a separate sign-in".
// A long task's check-in is a question like any other ("Keep going" / "Stop here").
// The composer's / and @ menus are ui/composer.js; it asks composerItems {kind, query, seq} and
// gets {type:"composerItems", seq, kind, items}.
//
// We send: ready | send {text, mentions?, history?, background?, separate? (16)} | sendNow {text, mentions?, history?} | takeOver | resume | stop |
// newTask | focusTask {id} | stopTask {id} | backgroundTask {id} | stopAll | openTasks (dock) | panelFocus {on} |
// approve {id, answer:"once"|"task"|"always"|"never"|"no"} | undo {id} | setup {provider, key} |
// signIn | cancelSignIn | changeProvider | closeSetup | useProvider {provider} | forget {provider} |
// chooseModel {model} | effort {effort} | newChat | openChat {id} | deleteChat {id} |
// deleteAllChats | keepChats {keep} | continue | close | open | showMe | openLink {url} |
// size {width, height} (dock) | focusPage | memoryOpen | memoryClose | memoryEdit {file, index, text} |
// memoryDelete {file, index} | memorySetEnabled {on} | memoryForgetAll | memoryUndo {id} | notes |
// closeNotes | noteSave {name, text, seq} | noteOff {name, off} | noteDelete {name} |
// setSite {site, level:"act"|"read"|"blocked"|null} | setSwitch {name, on} | mcpRefresh |
// mcpAdd {kind:"remote", url, name, token} | mcpAdd {kind:"local", command, args, env, name} |
// mcpSet {id, enabled} | mcpSet {id, askEveryTime} | mcpTool {id, tool, on} | mcpRemove {id} |
// mcpSignIn {id} | mcpSignOut {id} | googleSetup {clientId, clientSecret} | openFile {id} |
// showFile {id} | addFolder | removeFolder {path} | composerItems {kind, query, seq} |
// promptUsed {id} | promptSave {name, text} | promptEdit {id, name, text} | promptDelete {id} |
// promptImport {text} | historyAuto {on} | historyTold | detach {id} | vaultOpen | vaultClose |
// vaultActivity {on} | vaultAdd {site, username, password, totp} | vaultAddCard {number, expiry, cvc, name} |
// vaultImport {text} | vaultRemove {id} | vaultPolicy {id, policy} | vaultProfile {id, profile} | routineSave {id?, row?, draft:
// {name, prompt, schedule, report, provider, model}} | routineCreate {row} | routineCancel {row} |
// routineDelete {id} | routinePause {id, on} | routinePauseAll {on} | routineRun {id} |
// routineAtLogin {on} | routineOpen {id}. approve's answer may also be "routine" (Always for this
// routine). Tokens, environment values, the Google client secret and saved sign-ins and cards go to
// the host once, which keeps them in the credential store; they never come back.
// Keys never come back from the host: setup only shows "…4f2a".
//
// Voice (ui/dictation.js): the host also sends {type:"dictation", ..., settings:{speak,
// autoSend}}; we send voice {on} | voiceEdit | voiceEscape | voiceSetting {name, on} |
// openSettings {page}. The microphone is recorded by the host, never by this page.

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
  tab: '<svg viewBox="0 0 16 16"><rect x="2.25" y="3.25" width="11.5" height="9.5" rx="2"/><path d="M2.25 6.25h11.5"/></svg>',
  swap: '<svg viewBox="0 0 16 16"><path d="M3 5.5h9.5M10 3l2.5 2.5L10 8M13 10.5H3.5M6 8l-2.5 2.5L6 13"/></svg>',
  note: '<svg viewBox="0 0 16 16"><path d="M4.25 2.75h7.5v10.5L8 10.75l-3.75 2.5z"/></svg>',
  read: '<svg viewBox="0 0 16 16"><path d="M3.75 2.75h5.5l3 3v7.5h-8.5zM9.25 2.75v3h3M6 8.5h4M6 10.75h2.75"/></svg>',
  skip: '<svg viewBox="0 0 16 16"><path d="M4.5 8h7"/></svg>',
  pause: '<svg viewBox="0 0 16 16"><path d="M6 4v8M10 4v8"/></svg>',
  plug: '<svg viewBox="0 0 16 16"><path d="M6 2.25v3M10 2.25v3M4.25 5.25h7.5v2.5a3.75 3.75 0 0 1-7.5 0zM8 11.5v2.25"/></svg>',
  dots: '<svg viewBox="0 0 16 16"><path d="M3.5 8h.01M8 8h.01M12.5 8h.01" stroke-width="2.4"/></svg>',
  file: '<svg viewBox="0 0 16 16"><path d="M3.75 2.75h5.5l3 3v7.5h-8.5zM9.25 2.75v3h3"/></svg>',
  folder: '<svg viewBox="0 0 16 16"><path d="M2.25 4.25a1 1 0 0 1 1-1h3l1.5 1.5h5a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-9.5a1 1 0 0 1-1-1z"/></svg>',
  clock: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="5.75"/><path d="M8 4.75V8l2.25 1.5"/></svg>',
  mic: '<svg viewBox="0 0 16 16"><rect x="5.75" y="2" width="4.5" height="7.5" rx="2.25"/><path d="M3.5 7.75a4.5 4.5 0 0 0 9 0M8 12.25V14"/></svg>',
};

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const keyLabel = (k) => (MAC ? k.replace("Ctrl+", "⌘") : k);

let state = null;
let mode = "";
let lastDraftSeq = 0;
let lastFocus = 0;
let targetTab = null;
let unfolded = new Set(); // step groups the user opened
let shown = new Set(); // notes about ignored page text the user opened
let folded = new Set(); // ...or closed
let fanOpen = new Set(); // fan-out steps whose workers are shown
let setupChoice = ""; // which key form is open
let allChats = false; // the chat menu shows every saved chat, not just the 20 newest
const MENU_CHATS = 20;
let openSites = new Set(); // site groups open in the memory view
let noteEdit = null; // the site note being edited: {name ("" for a new one), text}
let noteSeq = 0;
let noteWaiting = 0; // the save the host hasn't answered yet
let sitesView = false; // Site permissions is open
let siteSent = false; // a typed site went to the host; its answer clears the field (or says why not)
let toolsView = false; // Tools and connections is open
let outsideView = false; // Let other apps use the browser is open
let addKind = ""; // which add form is open: "remote" | "local" | ""
let serverSent = false; // a new server went to the host; its answer closes the form (or says why not)
let openServer = ""; // the server whose tools are listed
let googleSetup = false; // Google's client setup is open
let googleSent = false; // a Google client went to the host; its answer closes the setup (or says why not)
let lastAsk = 0;
let lastTasksSeq = null; // the host asks to show the task list by bumping tasksSeq
let foldersView = false; // Files the agent can use is open, over the chat
let historyOn = null; // the Recent history chip for this message (null: the setting decides)
let historyNote = false; // its one-line explanation is showing
let researchNext = false; // Research (20) chosen for the next message
const RESEARCH_SUB = "Reads many sources in parallel and returns a cited table. Slower; uses more of your plan or key.";
let vaultSent = ""; // the Sign-ins form whose values went to the host; its answer clears it (or says why not)
let sheet = null; // {kind:"form", id?, focus} | {kind:"manage", paste}
let routinesView = false; // Routines is open
let rform = null; // the routine form: {id?, row?, sent (routines.saved when Save was pressed)|null}
let composerOwner = null; // which composer asked for / and @ items last
const quietOpen = new Set(); // folded "nothing new" lines the user opened
let voice = null; // the last dictation message

// ------------------------------------------------------------------ helpers

/** The provider's little mark. */
function mark(id) {
  if (id === "chatgpt") return `<span class="mark chatgpt">${I.bubble}</span>`;
  return `<span class="mark ${esc(id)}">${id === "anthropic" ? "A" : "O"}</span>`;
}

function favicon(tab) {
  if (tab && tab.favicon && /^(https?:|data:image\/)/.test(tab.favicon)) return `<img class="fav" src="${esc(tab.favicon)}" alt="">`;
  return `<span class="fav-blank" aria-hidden="true">${I.tab}</span>`;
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

const STEP_ICON = { run: I.spinner, done: I.check, fail: I.warn, unknown: I.warn, declined: I.x, skipped: I.skip };

function stepHtml(r) {
  const undo = r.undo ? `<button class="undo" data-undo="${r.id}">Undo</button>` : "";
  const detail = r.detail ? `<small>${esc(r.detail)}</small>` : "";
  return `<div class="step ${esc(r.state)}"><span class="node">${STEP_ICON[r.state] || I.check}</span><span class="what"><span>${esc(r.text)}</span>${detail}${fanoutHtml(r)}</span>${undo}</div>`;
}

/** A fan-out's workers (09), one line per item: open one to watch it, stop one still going. */
function fanoutHtml(r) {
  const f = r.fanout;
  if (!f || !f.items) return "";
  const open = fanOpen.has(r.id);
  const toggle = `<button type="button" class="fan-toggle" data-fan-toggle="${r.id}" aria-expanded="${open}">${open ? "Hide workers" : "Show workers"}</button>`;
  if (!open) return `<div class="fanout">${toggle}</div>`;
  const items = f.items.map((it) => {
    const task = it.task == null ? "" : Number(it.task);
    const going = task !== "" && (it.state === "run" || it.state === "needs");
    const stop = going ? `<button type="button" class="fan-stop" data-fan-stop="${task}" title="Stop this one" aria-label="Stop ${esc(it.title)}"><span class="sq"></span></button>` : "";
    return `<li class="fan-item" data-state="${esc(it.state)}"><button type="button" class="fan-open" data-fan-open="${task}" ${task === "" ? "disabled" : ""}><span class="fan-dot"></span><span class="fan-title">${esc(it.title)}</span><span class="fan-sum">${esc(it.summary)}</span></button>${stop}</li>`;
  }).join("");
  return `<div class="fanout">${toggle}<ul class="fan-list">${items}</ul></div>`;
}

/** A file the agent saved or downloaded; a click offers Open and Show in folder. */
function fileChipHtml(r) {
  const known = (state.files || []).some((f) => f.id === r.file);
  return `<button class="file-chip" data-file="${Number(r.file)}" ${known ? "" : "disabled"}><span class="fico">${I.file}</span><span class="ft"><span class="fname">${esc(r.text)}</span><small>${esc(r.detail)}</small></span></button>`;
}

/** Research's output (20): the table with every cell linked to its sources (or saying why it's
 *  empty), or the document; its sources; what couldn't be read, with Retry these; and Open, Copy
 *  and Save as CSV. */
function outputCardHtml(r) {
  const c = r.research;
  const cite = (s, label) => `<button type="button" class="cite" data-link="${esc(s.url)}" title="${esc(s.quote || s.site)}">${esc(label ?? s.id ?? s.n)}</button>`;
  const entry = (item) => {
    const value = item.value ? `<span class="cv">${esc(item.value)}</span>` : "";
    const cites = (item.evidence || item.sources || []).map((s) => cite(s)).join("");
    const note = item.note ? `<span class="cn">${esc(item.note)}</span>` : "";
    return `${value}${cites ? `<span class="cites">${cites}</span>` : ""}${note}`;
  };
  let body = "";
  if (c.kind === "table" && Array.isArray(c.rows)) {
    const head = (c.columns || []).map((h) => `<th>${esc(h)}</th>`).join("");
    const rows = c.rows.map((row) => `<tr>${row.map((cell) => `<td>${entry(cell)}</td>`).join("")}</tr>`).join("");
    body = `<div class="oc-table"><table><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table></div>`;
  } else if (Array.isArray(c.statements)) {
    body = `<div class="oc-doc">${c.statements.map((statement) => `<p>${entry(statement)}</p>`).join("")}</div>`;
  } else {
    body = `<div class="oc-doc">${rich(c.markdown || "")}</div>`;
  }
  const sources = c.evidence?.length
    ? `<details class="oc-sources oc-evidence"><summary>Captured passages</summary><ol>${c.evidence.map((s) => `<li>${cite(s, `${s.id} ${s.site}`)} “${esc(s.quote)}”</li>`).join("")}</ol></details>`
    : (c.sources || []).length
    ? `<details class="oc-sources"><summary>Sources</summary><ol>${c.sources.map((s) => `<li>${cite(s, `${s.n} ${s.site}`)}</li>`).join("")}</ol></details>`
    : "";
  const gone = c.unreachable || [];
  const retry = gone.some((u) => u.retry) ? `<p>Sign in where needed and press <button type="button" class="link" data-research-retry="${r.id}">Retry these</button></p>` : "";
  const unreach = gone.length ? `<div class="oc-unreach"><p class="oc-label">Couldn't read:</p><ul>${gone.map((u) => `<li>${esc(u.label)}</li>`).join("")}</ul>${retry}</div>` : "";
  const known = (state.files || []).some((f) => f.id === c.file && f.open);
  const csv = c.kind === "table" && c.csv ? `<button type="button" class="btn-quiet" data-research-csv="${r.id}">Save as CSV</button>` : "";
  const coverage = Array.isArray(c.evidence) ? c.coverage : "Saved before passage verification was available.";
  return `<div class="output-card" data-row="${r.id}">
    <div class="oc-head"><span class="fico">${I.file}</span><div class="oc-name"><b class="oc-title">${esc(c.title)}</b><small class="oc-line">${esc(c.line)}</small></div></div>
    ${coverage ? `<p class="oc-coverage">${esc(coverage)}</p>` : ""}${body}${sources}${unreach}
    <div class="oc-actions"><button type="button" class="btn-quiet" data-research-open="${Number(c.file)}" ${known ? "" : "disabled"}>Open</button><button type="button" class="btn-quiet" data-research-copy="${r.id}">Copy</button>${csv}</div>
  </div>`;
}

/** Research's plan (20): what it will read, where, and roughly how long and how much. */
function planHtml(a) {
  const buttons = (a.buttons || []).map((b, i) => (i === 0
    ? `<button class="btn-primary" data-answer="${esc(b.answer)}">${esc(b.label)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button>`
    : `<button class="btn-quiet" data-answer="${esc(b.answer)}">${esc(b.label)}</button>`)).join("");
  return `<div class="ask plan" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${I.read}</span><div><h3>${esc(a.title)}</h3></div></div>
    <dl class="plan-lines"><dt>Questions</dt><dd>${esc(a.questions)}</dd><dt>Sources</dt><dd>${esc(a.sources)}</dd><dt>Output</dt><dd>${esc(a.output)}</dd></dl>
    ${a.items && a.items.length ? `<ul class="items">${a.items.map((t) => `<li>${esc(t)}</li>`).join("")}</ul>` : ""}
    <p class="plan-est">${esc(a.estimate)}</p>
    <div class="actions">${buttons}<button class="btn-quiet" data-answer="no">${esc(a.no)}<kbd>Esc</kbd></button></div>
  </div>`;
}

function askHtml(a) {
  if (!a) return "";
  if (a.kind === "plan") return planHtml(a);
  if (a.kind === "handoff") {
    const done = (a.buttons && a.buttons[0]) || { answer: "once", label: "Done" };
    // The user does a step in the page: no "No", Stop ends the task (Esc too).
    return `<div class="ask handoff" data-ask="${a.id}">
    <div class="ask-head"><span class="ico">${I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    <div class="actions"><button class="btn-quiet solo" data-act="showMe">Show me</button><button class="btn-primary" data-answer="${esc(done.answer)}">${esc(done.label)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button><button class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button></div>
  </div>`;
  }
  // The first answer is Enter's; Esc is no. A site question also has "Never" under More.
  // While Windows Hello or Touch ID asks (a sign-in for the task), the answers wait.
  const wait = a.verifying ? " disabled" : "";
  const answers = (a.buttons || [])
    .map((b, i) => (i === 0
      ? `<button class="btn-primary" data-answer="${esc(b.answer)}"${wait}>${esc(b.label)}<kbd>${MAC ? "↵" : "Enter"}</kbd></button>`
      : `<button class="btn-quiet" data-answer="${esc(b.answer)}"${wait}>${esc(b.label)}</button>`))
    .join("");
  const more = a.more
    ? `<details class="more"><summary>More</summary><button class="btn-quiet danger" data-answer="${esc(a.more.answer)}">${esc(a.more.label)}</button></details>`
    : "";
  // A worker's question (09) says which item it's about.
  const item = a.item ? `<p class="ask-item">For ${esc(a.item)}</p>` : "";
  return `<div class="ask ${a.warn ? "warn" : ""}" data-ask="${a.id}">
    ${item}<div class="ask-head"><span class="ico">${a.warn ? I.warn : I.hand}</span><div><h3>${esc(a.title)}</h3><p>${esc(a.body)}</p></div></div>
    ${a.context ? `<p class="context">${esc(a.context)}</p>` : ""}
    ${a.url ? `<div class="url">${esc(a.url)}</div>` : ""}
    ${a.items && a.items.length ? `<ul class="items">${a.items.map((t) => `<li>${esc(t)}</li>`).join("")}</ul>` : ""}
    ${a.preview ? `<div class="preview">${esc(a.preview)}</div>` : ""}
    ${a.warning ? `<p class="warning">${I.warn}<span>${esc(a.warning)}</span></p>` : ""}
    ${a.note ? `<p class="ask-note" role="status">${esc(a.note)}</p>` : ""}
    ${a.verifying ? `<p class="verifying"><span class="spin">${I.spinner}</span>Confirm it's you with ${esc(a.verifying)}…</p>` : ""}
    <div class="actions">${answers}<button class="btn-quiet" data-answer="no">${esc(a.no)}<kbd>Esc</kbd></button></div>
    ${more}
  </div>`;
}

/** The task waits while the user uses its tab (a click there, or Take over). */
const pausedText = (p) => (p.long ? "Paused. Continue when you're done." : "Paused while you use this tab");
const resumeLabel = (p) => (p.by === "takeover" ? "Hand back" : "Continue");
function pausedHtml(p, task) {
  const background = task?.canBackground ? '<button type="button" class="btn-quiet solo" data-act="backgroundTask">Continue in background</button>' : "";
  return `<div class="ask paused">
    <div class="ask-head"><span class="ico">${I.pause}</span><div><h3>${esc(pausedText(p))}</h3><p>The agent goes on from the page as you leave it.</p></div></div>
    <div class="actions"><button class="btn-primary solo" data-act="resume">${resumeLabel(p)}</button>${background}<button class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button></div>
  </div>`;
}

/** A routine the agent proposed: nothing is made until the user's Create. */
function proposalHtml(r) {
  let d = {};
  try {
    d = JSON.parse(r.detail) || {};
  } catch {}
  const st = r.state || "open";
  const report = d.report === "every" ? "Report every run" : "Report only when something's new";
  const end = st === "open"
    ? `<div class="actions"><button type="button" class="btn-primary solo" data-prop="create">Create</button><button type="button" class="btn-quiet solo" data-prop="change">Change</button><button type="button" class="btn-quiet solo" data-prop="cancel">Cancel</button></div>`
    : st === "created"
      ? `<p class="pstate">Created. <button type="button" class="link" data-act="openRoutines">Routines</button></p>`
      : `<p class="pstate">Cancelled</p>`;
  return `<div class="proposal ${st}" data-prow="${r.id}">
    <div class="ask-head"><span class="ico">${I.clock}</span><div><h3>New routine — “${esc(r.text)}”</h3><p>${esc(d.when || "")} · ${report}</p></div></div>
    <p class="context">${esc(d.prompt || "")}</p>
    ${end}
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
      // A run of steps is one group, with a head that folds it; the files they made go with
      // them (and stay in sight while it's folded).
      const group = [];
      while (i < rows.length && (rows[i].kind === "step" || rows[i].kind === "file")) group.push(rows[i++]);
      i--;
      const key = `g${group[0].id}`;
      const last = i === rows.length - 1;
      // The last run's time goes on its last group of steps (its answer usually follows), and
      // not on an older task's steps when the last one took none.
      const lastGroup = !rows.slice(i + 1).some((r) => r.kind === "step" || r.kind === "user");
      const active = group.some((g) => g.state === "run") || (last && running);
      const isFolded = !active && (folded.has(key) || (!unfolded.has(key) && !(last && running)));
      const n = group.filter((g) => g.kind === "step").length;
      const secs = lastGroup && !running && s.lastRun ? ` · ${s.lastRun.secs} s` : "";
      const metrics = secs && s.runMetrics;
      const stats = metrics
        ? ` title="${metrics.modelTurns} model turns · ~${metrics.estimatedContextTokens.toLocaleString()} input tokens total · ${(metrics.providerWaitMs / 1000).toFixed(1)} s provider wait · ${(metrics.toolExecutionMs / 1000).toFixed(1)} s in tools"`
        : "";
      const head = active
        ? `<button class="steps-head" data-fold="${key}"><span class="spin">${I.spinner}</span>Working</button>`
        : `<button class="steps-head" data-fold="${key}"${stats}>${I.check}<span class="num">${n} ${n === 1 ? "step" : "steps"}${secs}</span>${isFolded ? I.right : I.chev}</button>`;
      const body = group.map((g) => (g.kind === "file" ? (g.research ? outputCardHtml(g) : fileChipHtml(g)) : stepHtml(g))).join("");
      blocks.push({ key, html: `<div class="steps ${isFolded ? "folded" : ""}">${head}${body}</div>` });
      continue;
    }
    const key = `r${r.id}`;
    if (r.kind === "user") {
      const chips = (s.chips && s.chips[r.id]) || [];
      const chipHtml = chips.length ? `<div class="msg-chips">${chips.map((c) => `<span class="mchip" data-kind="${esc(c.kind)}">${esc(c.label)}</span>`).join("")}</div>` : "";
      const acts = `<div class="msg-acts"><button type="button" class="save-prompt" data-save="${r.id}">Save as prompt</button><button type="button" class="save-prompt" data-repeat="${r.id}">Repeat…</button></div>`;
      blocks.push({ key, html: `<div class="msg-user-wrap"><div class="msg-user">${esc(r.text)}</div>${chipHtml}${acts}</div>` });
    }
    else if (r.kind === "proposal") blocks.push({ key, html: proposalHtml(r) });
    else if (r.kind === "quiet") {
      const open = quietOpen.has(r.id);
      blocks.push({ key, html: `<div class="quiet"><button type="button" class="quiet-row" data-quiet="${r.id}" aria-expanded="${open}">${I.clock}<span>${esc(r.text)}</span></button><div class="quiet-detail"${open ? "" : " hidden"}>${esc(r.detail)}</div></div>` });
    }
    else if (r.kind === "text") blocks.push({ key, html: `<div class="msg-agent">${rich(r.text)}</div>` });
    else if (r.kind === "note" && r.detail) {
      // Text a page aimed at the agent, kept from it: what was there, under Show.
      const open = shown.has(r.id);
      blocks.push({ key, html: `<div class="flag-note"><div class="flag-head">${I.shield}<span class="flag-text">${esc(r.text)}</span><button class="link" data-show="${r.id}" aria-expanded="${open}">${open ? "Hide" : "Show"}</button></div><div class="flag-detail"${open ? "" : " hidden"}>${esc(r.detail)}</div></div>` });
    } else if (r.kind === "note") blocks.push({ key, html: `<div class="divider-note">${esc(r.text)}</div>` });
    else if (r.kind === "notice" && r.link) {
      blocks.push({ key, html: `<div class="notice offer">${I.plug}<span>${esc(r.text)} <button type="button" class="link" data-link="${esc(r.link.url)}">${esc(r.link.label)}</button></span></div>` });
    }
    else if (r.kind === "notice") blocks.push({ key, html: `<div class="notice">${I.shield}<span>${esc(r.text)}</span></div>` });
    else if (r.kind === "resume") {
      const go = running ? "" : `<button class="btn-quiet solo" data-act="continue">Continue</button>`;
      blocks.push({ key, html: `<div class="resume">${I.warn}<span>${esc(r.text)}</span>${go}</div>` });
    }
    else if (r.kind === "memory") {
      const end = r.undone ? `<span class="undone">Undone</span>` : `<button class="link" data-mem-undo="${r.memoryId}">Undo</button>`;
      blocks.push({ key, html: `<div class="memory-row ${r.undone ? "is-undone" : ""}">${I.note}<span class="t">${esc(r.text)}</span>${end}</div>` });
    }
    else if (r.kind === "file") blocks.push({ key, html: `<div class="files-alone">${r.research ? outputCardHtml(r) : fileChipHtml(r)}</div>` });
    else if (r.kind === "error") {
      const link = r.link ? `<button class="link" data-link="${esc(r.link.url)}">${esc(r.link.label)}</button>` : "";
      blocks.push({ key, html: `<div class="msg-error">${I.warn}<div class="body">${esc(r.text)}${link ? `<br>${link}` : ""}</div></div>` });
    }
  }
  if (s.ask) blocks.push({ key: `ask${s.ask.id}`, html: askHtml(s.ask) });
  else if (s.paused) blocks.push({ key: "paused", html: pausedHtml(s.paused, s.task) });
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

// ------------------------------------------------------------------ other apps (21)

/** "5 min ago", for an epoch time in seconds. */
function agoSecs(t) {
  const secs = Math.max(0, Math.floor(Date.now() / 1000) - t);
  if (secs < 60) return "just now";
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)} h ago`;
  return `${Math.floor(secs / 86400)} d ago`;
}

const SETUP = [["claude", "Claude Code", "Run this in a terminal:"], ["codex", "Codex", "Add this to ~/.codex/config.toml:"], ["cursor", "Cursor", "Add this to ~/.cursor/mcp.json:"]];

function renderOutside() {
  const o = state.outside || { on: false, apps: [], asks: [], setup: {}, listening: true };
  const box = $("#outside");
  if (!box._built) {
    box.innerHTML = `
      <label class="switch outside-switch"><input type="checkbox" id="outside-on"><span>Let other apps use the browser</span></label>
      <p id="outside-note" class="sites-note outside-note"></p>
      <div id="outside-apps-box">
        <h4>Connected apps</h4>
        <div id="outside-apps" class="site-list"></div>
      </div>
      <h4>Set up an app</h4>
      <div id="outside-setups"></div>
      <p class="sites-note">Every question still comes here, and Stop or Esc stops what an app is doing. What an app reads is sent to that app and whatever service it uses.</p>
      <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeOutside">Back to the chat</button></div>`;
    box._built = true;
  }
  $("#outside-on").checked = !!o.on;
  $("#outside-note").textContent = !o.on
    ? "Off. Apps on this computer can't use your browser."
    : o.listening === false
      ? "Another window of this browser is taking apps' requests. Close it, then open this one again."
      : "Apps on this computer can ask to use your browser. You approve each app once, and you see everything they do.";
  $("#outside-apps-box").hidden = !o.on;
  const line = (a) => `${!a.allowed ? "Not allowed" : a.connected ? "Using the browser now" : `Last used ${agoSecs(a.lastUsed)}`}${a.exe ? ` · ${a.exe}` : ""}`;
  const rows = (o.apps || []).length
    ? o.apps.map((a) => `<div class="site-row outside-app" data-app="${esc(a.id)}"><span class="outside-who"><span class="site-name">${esc(a.name)}</span><small>${esc(line(a))}</small></span><button type="button" class="remove" data-outside-remove="${esc(a.id)}" aria-label="Remove ${esc(a.name)}" title="Remove: it asks again next time">${I.x}</button></div>`).join("")
    : '<p class="sites-empty">No apps yet. An app asks here the first time it wants to use the browser.</p>';
  const list = $("#outside-apps");
  if (list._html !== rows) {
    list.innerHTML = rows;
    list._html = rows;
  }
  const setups = SETUP.map(([k, name, how]) => `<div class="outside-setup" data-setup="${k}"><div class="outside-setup-head"><b>${name}</b><button type="button" class="btn-quiet solo" data-copy-setup="${k}">Copy</button></div><span>${how}</span><pre>${esc((o.setup || {})[k] || "")}</pre></div>`).join("");
  const sbox = $("#outside-setups");
  if (sbox._html !== setups) {
    sbox.innerHTML = setups;
    sbox._html = setups;
  }
}

/** An app asking to use the browser: a card for each, over whatever the panel shows. Only a
 *  click answers it (never Enter or Esc, which belong to the agent's own questions). */
function renderOutsideAsks() {
  const asks = (state.outside && state.outside.asks) || [];
  const html = asks.map((a) => `<div class="ask outside-ask" role="alertdialog" aria-label="${esc(a.name)} wants to use your browser" data-conn="${a.id}">
    <div class="ask-head"><span class="ico">${I.plug}</span><div><h3>${esc(a.name)} wants to use your browser</h3><p>It will see your open tabs and can read pages, and click and type with your approval, like the agent.</p></div></div>
    <p class="unverified" title="Any program can give itself a name">Unverified name · ${esc(a.path || a.exe || "unknown program")}</p>
    <div class="actions"><button class="btn-primary solo" data-outside-answer="allow">Allow</button><button class="btn-quiet solo" data-outside-answer="once">Allow once</button><button class="btn-quiet solo" data-outside-answer="deny">Don't allow</button></div>
  </div>`).join("");
  const box = $("#outside-asks");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
  box.hidden = !asks.length;
}

function openOutside() {
  closeVault();
  outsideView = true;
  sitesView = toolsView = routinesView = false;
  render();
}

function closeOutside() {
  outsideView = false;
  render();
  $("#input")?.focus();
}

async function copySetup(el) {
  const text = ((state.outside && state.outside.setup) || {})[el.dataset.copySetup] || "";
  if (await copyText(text)) el.textContent = "Copied";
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
  closeVault();
  toolsView = true;
  sitesView = outsideView = false;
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

// ------------------------------------------------------------------ files

/** "Files the agent can use": the folders the user shared, and where outputs go. */
function renderFolders() {
  const folders = state.folders || [];
  const list = folders.length
    ? `<div class="folder-list">${folders
        .map((f) => `<div class="folder"><span class="fico">${I.folder}</span><span class="ft"><b>${esc(f.name)}</b><small>${esc(f.path)}</small></span><button type="button" class="btn-quiet solo" data-remove-folder="${esc(f.path)}">Remove</button></div>`)
        .join("")}</div>`
    : `<div class="folder-empty">No folders yet. The agent can't read or upload your files until you share a folder.</div>`;
  const html = `
    <h1>Files the agent can use</h1>
    <p class="lead">The agent can read the files in these folders and attach them to forms on pages, asking you first for each site. It never changes or deletes them.</p>
    ${list}
    <div class="folder-actions"><button type="button" class="btn-primary solo" data-act="addFolder">${I.plus}Add a folder…</button></div>
    <div class="fine">${I.file}<span>What the agent saves (tables, notes) goes to Downloads/Agent, and its downloads to Downloads. It can use those too.</span></div>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeFolders">Back to the chat</button></div>`;
  const box = $("#folders");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
}

/** The chat's files, above the composer: "2 files · listings.csv · summary.md". */
function renderOutputs() {
  const files = state.files || [];
  const box = $("#outputs");
  box.hidden = !files.length;
  const count = `${files.length} ${files.length === 1 ? "file" : "files"}`;
  const html = `<span class="count">${I.file}${count}</span>${files.map((f) => `<span class="sep">·</span><button type="button" class="out" data-file="${Number(f.id)}" title="${esc(f.path)}">${esc(f.name)}</button>`).join("")}`;
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
}

function fileMenu(anchor, id) {
  const f = (state.files || []).find((f) => f.id === id);
  if (!f) return;
  const items = [];
  if (f.open) items.push({ label: "Open", icon: I.open, run: () => send("openFile", { id }) });
  items.push({ label: "Show in folder", icon: I.folder, run: () => send("showFile", { id }) });
  openMenu(anchor, items);
}

// ------------------------------------------------------------------ sign-ins the agent can use (15)

const POLICIES = [["ask", "Ask every time"], ["task", "Ask once per task"], ["always", "Always"], ["never", "Never"]];
const CARD_POLICIES = [["ask", "Ask every time"], ["never", "Never"]];

function setHtml(el, html) {
  if (el._html === html) return;
  el.innerHTML = html;
  el._html = html;
}

function vaultRowHtml(e, v) {
  const card = e.kind === "card";
  const name = card ? e.username : e.site;
  const sub = (card ? ["Card", e.used] : [e.username, e.totp && "6-digit codes", e.used]).filter(Boolean).join(" · ");
  const waiting = v.verifying === e.id;
  const opts = (card ? CARD_POLICIES : POLICIES).map(([val, l]) => `<option value="${val}"${val === e.policy ? " selected" : ""}>${l}</option>`).join("");
  const profiles = !card && v.profiles?.length ? `<select class="vault-profile" data-vault-profile aria-label="Profile for ${esc(e.username || name)}">
    <option value="">Any profile</option>${v.profiles.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join("")}</select>` : "";
  return `<div class="vault-row" data-entry="${esc(e.id)}">
    <div class="vault-who"><span class="site-name">${esc(name)}</span><small class="vault-sub">${esc(sub)}</small>${
      e.lapsed ? `<small class="lapsed">Not used for 30 days, so it asks again.</small>` : ""}${
      waiting ? `<small class="verifying">Confirm it's you with ${esc(v.verifier)}…</small>` : ""}${profiles}</div>
    <select data-vault-policy aria-label="When the agent may use ${esc(name)}"${waiting ? " disabled" : ""}>${opts}</select>
    <button type="button" class="remove" data-vault-remove="${esc(e.id)}" aria-label="Remove ${esc(name)}" title="Remove">${I.x}</button>
  </div>`;
}

/** One line of the activity log. */
function activityText(l) {
  const as = l.account ? ` as ${l.account}` : "";
  const card = l.account || "a card";
  const lines = {
    filled: { "sign-in": `Signed in to ${l.site}${as}`, code: `Filled a code on ${l.site}${as}`, card: `Filled ${card} on ${l.site}` },
    refused: { "sign-in": `Didn't sign in to ${l.site}`, code: `Didn't fill a code on ${l.site}`, card: `Didn't fill a card on ${l.site}` },
    declined: { "sign-in": `You said no to signing in to ${l.site}${as}`, code: `You said no to a code on ${l.site}${as}`, card: `You said no to filling ${card} on ${l.site}` },
  };
  const what = (lines[l.outcome] && lines[l.outcome][l.what]) || `${l.what} on ${l.site}: ${l.outcome}`;
  return [l.when, what + (l.why ? `: ${l.why}` : ""), l.task].filter(Boolean).join(" · ");
}

function renderVault() {
  const v = state.vault;
  const box = $("#vault");
  if (!box._built) {
    box.innerHTML = `
      <p class="sites-note vault-intro">The agent can sign in with these without seeing them; each use follows its setting, and a card asks every time. They're kept in this computer's credential store.</p>
      <h4>Saved</h4>
      <div id="vault-list" class="site-list"></div>
      <div id="vault-msg"></div>
      <h4>Add a sign-in</h4>
      <form id="vault-add" class="vault-form" autocomplete="off">
        <input name="site" placeholder="github.com" spellcheck="false" aria-label="Site">
        <input name="username" placeholder="Username or email" spellcheck="false" aria-label="Username">
        <input name="password" type="password" placeholder="Password" aria-label="Password" autocomplete="new-password">
        <input name="totp" placeholder="Authenticator setup key (optional)" spellcheck="false" aria-label="Authenticator setup key, for 6-digit codes" title="The key a site shows when you set up an authenticator app. The agent can then fill its 6-digit codes.">
        <button type="submit" class="btn-quiet solo">Save</button>
      </form>
      <h4>Add a card</h4>
      <form id="vault-card" class="vault-form" autocomplete="off">
        <input name="number" inputmode="numeric" placeholder="Card number" aria-label="Card number">
        <div class="vault-pair"><input name="expiry" placeholder="MM/YY" aria-label="Expiry"><input name="cvc" type="password" inputmode="numeric" placeholder="Security code" aria-label="Security code" autocomplete="off"></div>
        <input name="name" placeholder="Name on card" aria-label="Name on card">
        <button type="submit" class="btn-quiet solo">Save card</button>
      </form>
      <div class="vault-tools">
        <label class="btn-quiet solo vault-import">Import passwords file…<input id="vault-import" type="file" accept=".csv,text/csv" hidden></label>
        <button type="button" class="btn-quiet solo" data-act="vaultActivity">Activity</button>
      </div>
      <div id="vault-log-box"></div>
      <div class="back-row"><button type="button" class="btn-quiet solo" data-act="vaultClose">Back to the chat</button></div>`;
    box._built = true;
  }
  const list = v.entries || [];
  setHtml($("#vault-list"), list.length
    ? list.map((e) => vaultRowHtml(e, v)).join("")
    : `<p class="sites-empty vault-empty">Nothing saved yet. Add a sign-in, or import the passwords file Edge or Chrome exports.</p>`);
  // Each list shows what's saved: a change waiting for Windows Hello (or refused) isn't, yet.
  box.querySelectorAll(".vault-row").forEach((row) => {
    const e = list.find((x) => x.id === row.dataset.entry);
    if (!e) return;
    row.querySelector("[data-vault-policy]").value = e.policy;
    const profile = row.querySelector("[data-vault-profile]");
    if (profile) profile.value = v.profiles.some((p) => p.id === e.profile) ? String(e.profile) : "";
  });
  setHtml($("#vault-msg"), v.error
    ? `<div class="setup-error" role="alert">${esc(v.error)}</div>`
    : v.notice ? `<div class="notice vault-notice" role="status">${esc(v.notice)}</div>` : "");
  // What was typed goes once; the form clears when the host saved it.
  if (vaultSent && !v.error) $(`#${vaultSent}`).reset();
  vaultSent = "";
  box.querySelector('[data-act="vaultActivity"]').textContent = v.activity ? "Hide activity" : "Activity";
  setHtml($("#vault-log-box"), !v.activity ? ""
    : v.activity.length ? `<ul class="vault-log">${v.activity.map((l) => `<li>${esc(activityText(l))}</li>`).join("")}</ul>`
    : `<p class="vault-log empty">Nothing yet. Every fill, refusal and no is kept for 30 days.</p>`);
}

function openVault() {
  sitesView = toolsView = foldersView = routinesView = outsideView = false;
  send("vaultOpen");
}

/** Another view opens over Sign-ins: the host stops sending it. */
function closeVault() {
  if (state && state.vault) send("vaultClose");
}

function importPasswords(input) {
  const file = input.files && input.files[0];
  input.value = "";
  if (file) file.text().then((text) => send("vaultImport", { text }));
}

// ------------------------------------------------------------------ panel

function renderPanel() {
  const s = state;
  const setup = !!s.setup;
  // A new question needs the transcript: it shows over every other view.
  if (s.ask && s.ask.id !== lastAsk) {
    sitesView = toolsView = outsideView = false;
    foldersView = false;
    routinesView = false;
  }
  lastAsk = s.ask ? s.ask.id : 0;
  const sites = !setup && sitesView;
  const tools = !setup && toolsView;
  const outside = !setup && !sites && !tools && outsideView;
  const folders = !setup && !sites && !tools && !outside && foldersView;
  const routines = !setup && !sites && !tools && !outside && !folders && routinesView;
  const vault = !setup && !sites && !tools && !outside && !folders && !routines && !!s.vault && !s.ask;
  const memory = !setup && !sites && !tools && !outside && !folders && !routines && !vault && !!s.memory && !s.ask;
  const notes = !setup && !sites && !tools && !outside && !folders && !routines && !vault && !memory && !!s.notes && !s.ask;
  if (!notes) noteEdit = null;
  renderRoutineForm();
  renderOutsideAsks();
  $("#title").textContent = setup ? "Agent" : sites ? "Site permissions" : tools ? "Tools and connections" : outside ? "Other apps" : routines ? "Routines" : vault ? "Sign-ins" : memory ? "Memory" : s.chat.title || "Agent";
  // Another task needs the user: a mark on the task switcher.
  $("#chats").classList.toggle("attn", (s.tasks || []).some((t) => t.state === "needs" && !t.focused));
  // A new task can start while this one runs (it carries on in the task list).
  $("#new-chat").disabled = !s.chat.rows.length;
  $("#setup").hidden = !setup;
  $("#sites").hidden = !sites;
  $("#tools").hidden = !tools;
  $("#outside").hidden = !outside;
  $("#folders").hidden = !folders;
  $("#routines").hidden = !routines;
  $("#vault").hidden = !vault;
  $("#memory").hidden = !memory;
  $("#notes").hidden = !notes;
  const view = setup || sites || tools || outside || folders || routines || vault || memory || notes;
  $("#transcript").hidden = view;
  const status = s.runOutcome;
  const showStatus = !view && s.phase === "idle" && status && status.status !== "completed";
  $("#run-status").hidden = !showStatus;
  $("#run-status").textContent = showStatus ? status.label + (status.unknownEffects ? " ? Some action effects are unknown" : "") : "";
  $("#chat-error").hidden = !s.chatError;
  $("#chat-error").textContent = s.chatError || "";
  // A worker (09) is read-only: no composer, a way back to its task instead.
  const worker = !view && s.worker;
  $("#composer").hidden = view || !!worker;
  if ($("#composer").hidden && $("#target-picker").getAttribute("aria-expanded") === "true") closeMenu();
  $("#worker-bar").hidden = !worker;
  if (worker) {
    $("#worker-bar .wb-text").textContent = `A worker of “${worker.parentTitle || "a task"}”`;
    $("#worker-bar button").dataset.fanOpen = worker.parent;
  }
  if (view) $("#outputs").hidden = true;
  if (setup) return renderSetup();
  if (sites) return renderSites();
  if (tools) return renderTools();
  if (outside) return renderOutside();
  if (folders) return renderFolders();
  if (routines) return renderRoutines();
  if (vault) return renderVault();
  if (memory) return renderMemory();
  if (notes) return renderNotes();
  renderTranscript();
  renderOutputs();

  renderTargetPicker(s);
  const tab = s.phase === "idle" ? s.current : s.tab || s.current;
  $("#ctx").hidden = !$("#target-picker").hidden || !tab || !tab.url;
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
    composer.setText(s.draft);
    fit();
  }
}

function fit() {
  const input = $("#input");
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 160)}px`;
  composer.paint();
  sendButtons();
}

function renderTargetPicker(s) {
  const button = $("#target-picker");
  button.hidden = s.phase !== "idle" || !Array.isArray(s.tabGroups) || (!s.tabGroups.length && targetTab === null);
  if (button.hidden) {
    if (button.getAttribute("aria-expanded") === "true") closeMenu();
    return;
  }
  const tab = targetTabEntry();
  const title = targetTab === null ? s.current?.title || "Current tab" : tab?.title || "Tab unavailable";
  const status = tab?.busy ? `${title} (in use)` : title;
  if ($("#target-title").textContent !== status) $("#target-title").textContent = status;
  button.toggleAttribute("data-picked", targetTab !== null);
  const label = targetTab === null && s.current?.title ? `Current tab · ${title}` : status;
  button.title = label;
  button.setAttribute("aria-label", `Target tab: ${label}`);
}

function targetTabEntry() {
  for (const group of state?.tabGroups || []) {
    const tab = group.tabs.find((entry) => entry.id === targetTab);
    if (tab) return tab;
  }
}

function targetTabUnavailable() {
  if ($("#target-picker").hidden || targetTab === null) return false;
  const tab = targetTabEntry();
  return !tab || tab.busy;
}

/** Send shows once there's something to send, with its menu (Run in background; Send now while
 *  the agent works). */
function sendButtons() {
  if (!state) return;
  const text = $("#input").value.trim();
  const busy = state.phase !== "idle";
  const unavailable = targetTabUnavailable();
  $("#send").disabled = !text || unavailable;
  $("#send").hidden = busy && !text;
  $("#send-more").hidden = !text || unavailable;
}

/** Send: with the next request. Send now (while it works): changes course at once. Run in
 *  background: a task of its own that never changes what's on screen. */
function submit(now = false, background = false, separate = false) {
  if (dictation.listening || targetTabUnavailable()) return;
  const input = $("#input");
  const { text: raw, mentions } = composer.value();
  const text = raw.trim();
  if (!text) return;
  const extra = { text };
  if (!$("#target-picker").hidden && targetTab !== null) extra.targetTab = targetTab;
  if (mentions.length) extra.mentions = mentions;
  if (historyChipOn()) extra.history = true;
  if (background) extra.background = true;
  if (background && separate) extra.separate = true;
  if (researchNext) {
    // Research (20) runs as a task of its own; it goes with this message only.
    extra.research = true;
    researchNext = false;
    if (state) renderAttached();
  }
  send(now && !background && state && state.phase !== "idle" ? "sendNow" : "send", extra);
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
  const research = researchNext ? `<span class="ctx attached-chip research-chip"><span>Research</span><button type="button" class="ctx-x" data-research-off="" aria-label="Don't research">${I.x}</button></span>` : "";
  const html = research + list.map((a) => `<span class="ctx attached-chip" data-kind="${esc(a.kind)}"><span>${esc(a.label)}</span><button type="button" class="ctx-x" data-detach="${a.id}" aria-label="Remove">${I.x}</button></span>`).join("");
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

function sendMenu() {
  const items = [{ label: "Send", keys: MAC ? "↵" : "Enter", run: () => submit() }];
  if (state && state.phase !== "idle") items.push({ label: "Send now", keys: MAC ? "⌘↵" : "Ctrl+Enter", run: () => submit(true) });
  items.push({ label: "Run in background", keys: MAC ? "⌥↵" : "Alt+Enter", run: () => submit(false, true) });
  // In a temporary profile of its own (16), so it never touches the user's sign-ins.
  if (state?.separateSignIn) items.push({ label: "Run with a separate sign-in", run: () => submit(false, true, true) });
  openMenu($("#send-more"), items);
  // Back to the composer once one is chosen.
  $("#menu").querySelectorAll(".mi").forEach((el) => el.addEventListener("click", () => $("#input").focus()));
}

// ------------------------------------------------------------------ voice

const dictation = dictationField({ field: $("#input"), ghost: $("#ghost"), changed: fit, submit });

function renderVoice() {
  const m = voice;
  const mic = $("#mic");
  const on = dictation.listening;
  mic.classList.toggle("on", on);
  mic.setAttribute("aria-pressed", String(on));
  // The host names the key as its system writes it (Ctrl+Space, ⌃Space).
  const key = m?.key || (MAC ? "⌃Space" : "Ctrl+Space");
  mic.title = on ? `Stop listening (${key})` : `Hold to talk (${key}), or click`;
  const st = dictationStatus(m);
  const lines = [];
  if (st) {
    if (st.kind === "listening" || st.kind === "finishing") lines.push(`<div class="line"><span class="rec"></span><span>${esc(st.text)}…</span><kbd>Esc</kbd></div>`);
    else if (st.kind === "countdown") lines.push(`<div class="line"><span>${esc(st.text)} · <button type="button" class="link" data-voice-edit>Edit</button></span></div>`);
    else if (st.kind === "error") lines.push(`<div class="line error">${I.warn}<span>${esc(st.text)}${st.settings ? ` <button type="button" class="link" data-settings="${esc(st.settings)}">Open settings</button>` : ""}</span></div>`);
    else lines.push(`<div class="line"><span>${esc(st.text)}</span></div>`);
    if (st.notice) lines.push(`<div class="line notice">${I.shield}<span>${esc(st.notice)}</span></div>`);
  }
  const bar = $("#voice-bar");
  const html = lines.join("");
  if (bar._html !== html) {
    bar.innerHTML = html;
    bar._html = html;
  }
  bar.hidden = !html;
}

/** A key or a click in the field during the countdown: keep the text, don't send it. */
function voiceEdit() {
  if (dictation.takeBack()) {
    send("voiceEdit");
    renderVoice();
    return true;
  }
  return false;
}

// ------------------------------------------------------------------ dock

function renderDock() {
  const s = state;
  const tab = s.tab;
  // Other tasks running: a pill that opens the panel on the task list.
  const others = s.others ? `<button class="dock-pill" data-act="openTasks" title="Show every task">+${s.others} running</button>` : "";
  const openChat = `${others}<button class="dock-link" data-act="open">Open chat</button>`;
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
  } else if (s.phase !== "idle" && s.task && s.task.startedBg) {
    const show = `<button class="dock-link" data-act="open">Show</button>`;
    html = `<div class="dock"><div class="dock-bar"><span class="node busy">${I.spinner}</span><span class="dock-what">Started in the background</span><span class="vr"></span>${others}${show}</div></div>`;
  } else if (s.phase !== "idle") {
    const step = s.step ? s.step[0].toUpperCase() + s.step.slice(1) : "Working";
    const takeOver = `<button class="dock-link" data-act="takeOver" title="Pause the agent and use its tab yourself">Take over</button>`;
    html = `<div class="dock"><div class="dock-bar"><span class="node busy">${I.spinner}</span><span class="dock-what shim">${esc(step)}</span>${where}<span class="vr"></span>${takeOver}${stop}${openChat}</div></div>`;
  } else {
    html = `<div class="dock"><div class="dock-bar"><span class="node ok">${s.runOutcome && s.runOutcome.status !== "completed" ? I.warn : I.check}</span><span class="dock-what">${esc(s.dockText || "Done.")}</span>${where}<span class="vr"></span>${showMe}${openChat}</div></div>`;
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

// ------------------------------------------------------------------ routines (19)

const routineList = () => (state && state.routines && state.routines.list) || [];

/** Its last run, or what holds it now. */
function routineLast(r) {
  if (r.attention) return `Needs attention: ${r.attention.question}`;
  if (r.running) return "Running now";
  if (!r.lastLabel) return "Not run yet";
  return r.last ? `${r.lastLabel} · ${r.last}` : r.lastLabel;
}

function routineNext(r) {
  if (r.paused || state.routines.pausedAll) return "Paused";
  if (!r.next) return "";
  return `${r.trigger ? "Next check" : "Next"}: ${r.next}`;
}

/** Its line in the chat menu. */
function routineSub(r) {
  if (r.attention) return "Needs attention";
  if (r.running) return "Running now";
  if (r.paused) return "Paused";
  if (r.lastLabel) return r.last ? `${r.lastLabel} · ${r.last}` : r.lastLabel;
  return r.when;
}

function openRoutines() {
  closeMenu();
  closeVault();
  routinesView = true;
  sitesView = toolsView = foldersView = outsideView = false;
  render();
}

function closeRoutines() {
  routinesView = false;
  render();
  $("#input")?.focus();
}

function renderRoutines() {
  const all = state.routines || { list: [] };
  const list = all.list || [];
  const rows = list.length
    ? list.map((r) => `<div class="rrow ${r.attention ? "attn" : ""} ${r.paused ? "paused" : ""}" data-rid="${esc(r.id)}">
        <button type="button" class="rname" data-ract="open">${r.attention ? I.hand : I.clock}<span>${esc(r.name)}</span></button>
        <span class="rwhen">${esc(r.when)}</span>
        <span class="rlast">${esc(routineLast(r))}</span>
        <span class="rnext">${esc(routineNext(r))}</span>
        <div class="pacts"><button type="button" data-ract="pause">${r.paused ? "Resume" : "Pause"}</button><button type="button" data-ract="run" ${r.running ? "disabled" : ""}>Run now</button><button type="button" data-ract="edit">Edit</button><button type="button" data-ract="delete">Delete</button></div>
      </div>`).join("")
    : `<p class="rempty">No routines yet. Hover a message you sent and choose Repeat…, or make one here.</p>`;
  const html = `
    <h1>Routines</h1>
    <p class="lead">Tasks the agent does on a schedule or when a page changes, while this browser is open. Anything it isn't already allowed to do waits for you.</p>
    <div class="rtop"><button type="button" class="btn-primary solo" data-ract="new">${I.plus}New routine…</button><label class="switch"><input type="checkbox" data-rall><span>Pause all routines</span></label></div>
    <div class="rlist">${rows}</div>
    <label class="switch rlogin"><input type="checkbox" data-rlogin><span>Start at login, hidden, so routines can run</span></label>
    <div class="rerr" role="alert">${esc(all.error || "")}</div>
    <div class="back-row"><button type="button" class="btn-quiet solo" data-act="closeRoutines">Back to the chat</button></div>`;
  const box = $("#routines");
  if (box._html !== html) {
    box.innerHTML = html;
    box._html = html;
  }
  box.querySelector("input[data-rall]").checked = !!all.pausedAll;
  box.querySelector("input[data-rlogin]").checked = !!all.atLogin;
}

function routineAction(act, el) {
  if (act === "new") return openRoutineForm({});
  if (act === "cancelForm") return closeRoutineForm();
  const id = el.closest(".rrow")?.dataset.rid;
  const r = routineList().find((x) => x.id === id);
  if (!r) return;
  if (act === "open") send("routineOpen", { id });
  else if (act === "pause") send("routinePause", { id, on: !r.paused });
  else if (act === "run") send("routineRun", { id });
  else if (act === "edit") openRoutineForm({ id, draft: r });
  else if (act === "delete") {
    openMenu(el, [
      { heading: `Delete “${r.name}”? Its chat stays.` },
      { label: "Delete routine", icon: I.x, run: () => send("routineDelete", { id }) },
      { label: "Cancel", run: () => {} },
    ]);
  }
}

const rfield = (name) => $("#rform").elements.namedItem(name);

/** Open the form: a new routine, one to edit ({id}), or a proposal's (row) with its draft. */
function openRoutineForm({ id = null, row = null, draft = {} }) {
  closeMenu();
  rform = { id, row, sent: null };
  const sch = draft.schedule || { kind: "daily", at: "09:00" };
  rfield("name").value = draft.name || "";
  rcomposer.setText(draft.prompt || "");
  rfield("kind").value = sch.kind || "daily";
  const [date, time] = sch.kind === "once" ? String(sch.at || "").split("T") : ["", sch.at];
  rfield("date").value = date || "";
  rfield("at").value = time || "09:00";
  rfield("minutes").value = sch.kind === "every" ? sch.minutes : 60;
  const days = sch.kind === "weekly" ? sch.days || [] : [];
  for (const c of $("#rform").querySelectorAll("[name=day]")) c.checked = days.includes(Number(c.value));
  const t = (sch.kind === "trigger" && sch.trigger) || {};
  rfield("url").value = t.url || "";
  rfield("watch").value = t.watch || "";
  rfield("check").value = t.minutes || 30;
  for (const r of $("#rform").querySelectorAll("[name=report]")) r.checked = r.value === (draft.report === "every" ? "every" : "changes");
  const models = (state && state.models) || [];
  const current = models.find((m) => state.provider && m.id === state.provider.model);
  const model = rfield("model");
  model.innerHTML = `<option value="">Default${current ? ` (${esc(current.label)})` : ""}</option>${models.map((m) => `<option value="${esc(m.id)}">${esc(m.label)}</option>`).join("")}`;
  model.value = models.some((m) => m.id === draft.model) ? draft.model : "";
  $("#rform-title").textContent = id ? "Edit routine" : "New routine";
  $('#rform button[type="submit"]').textContent = row ? "Create" : "Save";
  $("#rform .perr").textContent = "";
  showKindFields();
  $("#rsheet").hidden = false;
  rfield("name").focus();
}

function closeRoutineForm() {
  rform = null;
  rcomposer.close();
  $("#rsheet").hidden = true;
}

const KIND_FIELDS = { once: ["date", "at"], every: ["minutes"], daily: ["at"], weekdays: ["at"], weekly: ["at", "days"], trigger: ["url", "watch", "check"] };
function showKindFields() {
  const want = KIND_FIELDS[rfield("kind").value] || [];
  for (const el of $("#rform").querySelectorAll("[data-k]")) el.hidden = !want.includes(el.dataset.k);
}

/** The form's routine, as the host takes it. */
function routineDraft() {
  const kind = rfield("kind").value;
  const at = rfield("at").value;
  const num = (n) => Number(rfield(n).value) || 0;
  const schedule = kind === "once" ? { kind, at: `${rfield("date").value}T${at}` }
    : kind === "every" ? { kind, minutes: num("minutes") }
    : kind === "weekly" ? { kind, days: [...$("#rform").querySelectorAll("[name=day]:checked")].map((c) => Number(c.value)), at }
    : kind === "trigger" ? { kind, trigger: { kind: "page", url: rfield("url").value.trim(), watch: rfield("watch").value.trim(), minutes: num("check") } }
    : { kind, at };
  const report = $("#rform [name=report]:checked")?.value || "changes";
  return { name: rfield("name").value.trim(), prompt: rfield("prompt").value.trim(), schedule, report, provider: (state.provider && state.provider.id) || "", model: rfield("model").value };
}

function saveRoutineForm() {
  const draft = routineDraft();
  if (!draft.prompt) return rfield("prompt").focus();
  const extra = { draft };
  if (rform.id) extra.id = rform.id;
  if (rform.row != null) extra.row = rform.row;
  rform.sent = (state.routines && state.routines.saved) || 0;
  $("#rform .perr").textContent = "";
  send("routineSave", extra);
}

/** The host's answer to Save: it went through (the form closes) or why not. */
function renderRoutineForm() {
  if (!rform || rform.sent == null || !state.routines) return;
  if ((state.routines.saved || 0) > rform.sent) return closeRoutineForm();
  $("#rform .perr").textContent = state.routines.error || "";
}

function proposalAction(act, el) {
  const id = Number(el.closest("[data-prow]").dataset.prow);
  if (act === "create") return send("routineCreate", { row: id });
  if (act === "cancel") return send("routineCancel", { row: id });
  const r = state.chat.rows.find((x) => x.id === id);
  let draft = {};
  try {
    draft = JSON.parse(r.detail) || {};
  } catch {}
  openRoutineForm({ row: id, draft });
}

// ------------------------------------------------------------------ menus

function openMenu(anchor, items) {
  const menu = $("#menu");
  const choosingTab = anchor.id === "target-picker";
  $("#target-picker").setAttribute("aria-expanded", choosingTab);
  menu.classList.toggle("tab-choice-menu", choosingTab);
  menu.innerHTML = items
    .map((it) => {
      if (it === "-") return '<div class="ms"></div>';
      if (it.heading) return `<div class="mlabel">${esc(it.heading)}</div>`;
      const keys = it.keys ? `<kbd>${esc(it.keys)}</kbd>` : "";
      // A task: its state's icon, its title and a line under it; the one on show is marked.
      const tick = it.sub ? it.icon : it.on ? I.check : it.icon || "";
      const label = it.sub ? `<span class="l"><span class="t">${esc(it.label)}</span><small>${esc(it.sub)}</small></span>` : `<span class="l">${esc(it.label)}</span>`;
      const role = it.radio ? `role="menuitemradio" aria-checked="${it.on}" aria-label="${esc(it.accessibleLabel)}"` : 'role="menuitem"';
      const mi = `<button class="mi ${it.cls || ""} ${it.sub ? "two" : ""} ${it.sub && it.on ? "on" : ""}" ${role} ${it.disabled ? "disabled" : ""} ${it.sub && it.on ? 'aria-current="true"' : ""}><span class="tick">${tick}</span>${label}${keys}</button>`;
      if (it.stop) return `<div class="mi-row">${mi}<button class="mi-stop" title="Stop" aria-label="Stop ${esc(it.label)}"><span class="sq"></span></button></div>`;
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
  // A running task's Stop leaves the list open: the others are still there to see.
  const stops = actions.filter((it) => it.stop);
  menu.querySelectorAll(".mi-stop").forEach((el, i) =>
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      stops[i].stop();
    }),
  );
  menu.hidden = false;
  const r = anchor.getBoundingClientRect();
  const m = menu.getBoundingClientRect();
  const below = r.bottom + 6 + m.height <= innerHeight;
  menu.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.width - 8))}px`;
  menu.style.top = `${below ? r.bottom + 6 : Math.max(8, r.top - 6 - m.height)}px`;
  const checked = choosingTab && menu.querySelector('.mi[aria-checked="true"]:not(:disabled)');
  (checked || menu.querySelector(".mi:not(:disabled)"))?.focus();
}

function closeMenu() {
  $("#menu").hidden = true;
  $("#target-picker").setAttribute("aria-expanded", "false");
}

function targetTabMenu() {
  const button = $("#target-picker");
  const pick = (id) => {
    targetTab = id;
    renderTargetPicker(state);
    sendButtons();
    button.focus();
  };
  const current = state.current?.title ? `Current tab · ${state.current.title}` : "Current tab";
  const items = [{ label: current, accessibleLabel: current, radio: true, on: targetTab === null, run: () => pick(null) }];
  for (const group of state.tabGroups || []) {
    items.push("-", { heading: group.label });
    for (const tab of group.tabs) {
      const label = tab.busy ? `${tab.title} (in use)` : tab.title;
      items.push({ label, accessibleLabel: `${label}, ${group.label}`, radio: true, on: tab.id === targetTab, disabled: !!tab.busy, run: () => pick(tab.id) });
    }
  }
  openMenu(button, items);
}

function modelMenu() {
  const s = state;
  const items = [{ heading: "Model" }];
  for (const m of s.models) items.push({ label: m.label, on: s.provider && m.id === s.provider.model, run: () => send("chooseModel", { model: m.id }) });
  if (s.effort) {
    items.push("-", { heading: "Effort" });
    for (const e of s.efforts) items.push({ label: e[0].toUpperCase() + e.slice(1), on: e === s.effort, run: () => send("effort", { effort: e }) });
  }
  // Research (20): for the next message only.
  items.push("-", { label: "Research", sub: RESEARCH_SUB, on: researchNext, icon: I.read, run: () => {
    researchNext = !researchNext;
    renderAttached();
  } });
  items.push("-", { label: "Use recent history automatically", on: !!s.historyAuto, icon: I.history, run: () => send("historyAuto", { on: !s.historyAuto }) });
  items.push("-", { label: "Site permissions…", icon: I.shield, run: () => {
    closeVault();
    sitesView = true;
    toolsView = outsideView = false;
    render();
  } });
  items.push({ label: "Sign-ins the agent can use…", icon: I.key, run: openVault });
  items.push({ label: "Tools and connections…", icon: I.plug, run: openTools });
  items.push({ label: "Let other apps use the browser…", icon: I.open, run: openOutside });
  items.push({ label: "Site notes", icon: I.read, run: () => {
    closeVault();
    send("notes");
  } });
  const vs = voice?.settings;
  if (vs) {
    items.push("-", { heading: "Voice" });
    items.push({ label: "Speech to text on this computer", on: true, disabled: true, run: () => {} });
    items.push({ label: "Send after speaking", on: vs.autoSend, run: () => send("voiceSetting", { name: "autoSend", on: !vs.autoSend }) });
    items.push({ label: "Read answers aloud", on: vs.speak, run: () => send("voiceSetting", { name: "speak", on: !vs.speak }) });
  }
  items.push("-", { label: "Change what runs the agent", icon: I.swap, run: () => send("changeProvider") });
  openMenu($("#model"), items);
}

/** A task's line under its title in the task list; one an app asked for says which. */
function taskLine(t) {
  const line = taskState(t);
  return t.app && t.app !== t.title ? `From ${t.app} · ${line}` : line;
}

function taskState(t) {
  const ago = (secs) => (secs < 60 ? "just now" : secs < 3600 ? `${Math.floor(secs / 60)} min ago` : `${Math.floor(secs / 3600)} h ago`);
  const where = t.tab && t.tab.host ? ` · ${t.tab.host}` : "";
  const step = t.step ? ` · ${t.step[0].toUpperCase()}${t.step.slice(1)}` : "";
  switch (t.state) {
    case "run": return `${t.background && t.origin === "user" ? "Working in background" : "Working"}${step}${where}`;
    case "needs": return t.unattended ? "Needs attention" : "Needs your OK";
    case "paused": return "Paused";
    case "waiting": return "Waiting to start";
    case "stopped": return "Stopped";
    case "partial": return "Partially completed";
    case "failed": return "Didn't finish";
    default: return t.ended == null ? "Done" : `Done · ${ago(t.ended)}`;
  }
}

const TASK_ICON = { run: I.spinner, needs: I.hand, paused: I.pause, waiting: I.history, done: I.check, partial: I.warn, stopped: I.skip, failed: I.warn };
const running = (t) => ["run", "needs", "paused", "waiting"].includes(t.state);

/** The title's menu: the tasks of this run (pick one to show it, Stop a running one), New
 *  task, then saved chats from before. */
function chatsMenu() {
  const s = state;
  if (s.setup) return;
  const busy = s.phase !== "idle";
  const items = [{ label: "New task", icon: I.plus, disabled: !s.chat.rows.length, run: () => send("newTask") }];
  if (s.task?.canBackground) {
    const id = s.task.id;
    items.push({ label: "Move to background", run: () => send("backgroundTask", { id }) });
  }
  if (s.chat.rows.length) items.push({ label: "Delete this chat", icon: I.x, disabled: busy, run: () => send("deleteChat", { id: s.chat.id }) });
  const tasks = s.tasks || [];
  if (tasks.length) {
    items.push("-", { heading: "Tasks" });
    for (const t of tasks) {
      const routine = t.origin === "routine";
      items.push({
        label: t.title,
        sub: taskLine(t),
        // A routine's run: a clock, unless it waits for the user.
        icon: routine && t.state !== "needs" ? I.clock : TASK_ICON[t.state] || "",
        cls: `task ${t.state} ${routine ? "from-routine" : ""}`,
        on: t.focused,
        run: () => send("focusTask", { id: t.id }),
        stop: running(t) ? () => send("stopTask", { id: t.id }) : null,
      });
    }
    if (tasks.filter(running).length >= 2) items.push({ label: "Stop all", icon: I.x, cls: "stop-all", run: () => send("stopAll") });
  }
  const history = s.history || [];
  if (history.length) {
    items.push("-", { heading: "Earlier" });
    const shown = allChats ? history : history.slice(0, MENU_CHATS);
    for (const c of shown) {
      items.push({ label: c.title || "Untitled", run: () => send("openChat", { id: c.id }), delId: c.id, del: () => send("deleteChat", { id: c.id }) });
    }
    if (shown.length < history.length) {
      items.push({ label: "More…", run: () => {
        allChats = true;
        chatsMenu();
      } });
    }
  }
  const routines = routineList();
  if (routines.length) {
    items.push("-", { heading: "Routines" });
    for (const r of routines) {
      items.push({ label: r.name, sub: routineSub(r), icon: r.attention ? I.hand : I.clock, cls: `routine ${r.attention ? "needs" : ""}`, run: () => send("routineOpen", { id: r.id }) });
    }
    items.push({ label: "Manage routines…", icon: I.clock, run: openRoutines });
  }
  items.push("-", { label: "Memory", icon: I.note, run: () => {
    closeVault();
    send("memoryOpen");
  } });
  if (!routines.length) items.push({ label: "Routines", icon: I.clock, run: openRoutines });
  items.push({ label: "Files the agent can use", icon: I.folder, run: () => showFolders(true) });
  if (s.keepChoices && s.keepChoices.length) {
    items.push("-", { heading: "Keep chats" });
    for (const k of s.keepChoices) items.push({ label: k.label, on: k.value === s.keepChats, run: () => send("keepChats", { keep: k.value }) });
    items.push({ label: "Delete all chats…", disabled: busy || tasks.some(running), run: confirmDeleteAll });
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

function showFolders(on) {
  foldersView = on;
  render();
  if (!on) $("#input")?.focus();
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
  // The dock's "+N running" opened the panel: show the task list.
  const tasksSeq = state.tasksSeq ?? 0;
  if (lastTasksSeq !== null && tasksSeq !== lastTasksSeq && !state.setup) {
    allChats = false;
    chatsMenu();
  }
  lastTasksSeq = tasksSeq;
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
  } else if (msg && msg.type === "composerItems") {
    (composerOwner || composer).receive(msg);
  } else if (msg && msg.type === "dictation") {
    voice = msg;
    dictation.update(msg);
    renderVoice();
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
  if (d.voiceEdit !== undefined) {
    voiceEdit();
    $("#input").focus();
  } else if (d.settings) send("openSettings", { page: d.settings });
  else if (d.act === "backgroundTask" && state.task?.canBackground) send("backgroundTask", { id: state.task.id });
  else if (d.answer) send("approve", { id: Number(el.closest("[data-ask]").dataset.ask), answer: d.answer });
  else if (d.fanToggle) {
    const id = Number(d.fanToggle);
    if (!fanOpen.delete(id)) fanOpen.add(id);
    render();
  } else if (d.fanOpen) send("focusTask", { id: Number(d.fanOpen) });
  else if (d.fanStop) send("stopTask", { id: Number(d.fanStop) });
  else if (d.remove) send("setSite", { site: d.remove, level: null });
  else if (d.vaultRemove) send("vaultRemove", { id: d.vaultRemove });
  else if (d.act === "vaultActivity") send("vaultActivity", { on: !(state.vault && state.vault.activity) });
  else if (d.act === "closeSites") closeSites();
  else if (d.act === "closeTools") closeTools();
  else if (d.act === "closeOutside") closeOutside();
  else if (d.outsideRemove) send("outsideRemove", { id: d.outsideRemove });
  else if (d.outsideAnswer) send("outsideAnswer", { id: Number(el.closest("[data-conn]").dataset.conn), answer: d.outsideAnswer });
  else if (d.copySetup) copySetup(el);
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
    else if (d.link === "#google") {
      openTools();
      const g = googleServer();
      if (!(g && g.google && g.google.clientSet)) showGoogleSetup();
    } else send("openLink", { url: d.link });
  } else if (d.choice) {
    setupChoice = setupChoice === d.choice ? "" : d.choice;
    render();
  } else if (d.file) fileMenu(el, Number(d.file));
  else if (d.removeFolder) send("removeFolder", { path: d.removeFolder });
  else if (d.act === "closeFolders") showFolders(false);
  else if (d.use) send("useProvider", { provider: d.use });
  else if (d.forget) send("forget", { provider: d.forget });
  else if (d.act === "useChatGPT") send("useProvider", { provider: "chatgpt" });
  else if (d.noteEdit || d.noteNew || d.noteCancel || d.noteSave || d.noteOff || d.noteDelete) noteClick(d);
  else if (d.save) {
    const row = state.chat.rows.find((r) => r.id === Number(d.save));
    if (row) openPromptForm({ text: row.text });
  } else if (d.repeat) {
    const row = state.chat.rows.find((r) => r.id === Number(d.repeat));
    if (row) openRoutineForm({ draft: { prompt: row.text } });
  } else if (d.ract) routineAction(d.ract, el);
  else if (d.prop) proposalAction(d.prop, el);
  else if (d.quiet) {
    const id = Number(d.quiet);
    if (!quietOpen.delete(id)) quietOpen.add(id);
    render();
  } else if (d.act === "openRoutines") openRoutines();
  else if (d.act === "closeRoutines") closeRoutines(); else if (d.pact) promptAction(d.pact, el);
  else if (d.detach) send("detach", { id: Number(d.detach) });
  else if (d.researchOff != null) {
    researchNext = false;
    renderAttached();
  } else if (d.researchRetry) send("researchRetry", { row: Number(d.researchRetry) });
  else if (d.researchCsv) send("researchCsv", { row: Number(d.researchCsv) });
  else if (d.researchOpen) send("openFile", { id: Number(d.researchOpen) });
  else if (d.researchCopy) {
    const row = state.chat.rows.find((r) => r.id === Number(d.researchCopy));
    if (row && row.research) copyText(row.research.copy || "").then((ok) => {
      if (ok && el.isConnected) {
        el.textContent = "Copied";
        setTimeout(() => { if (el.isConnected) el.textContent = "Copy"; }, 1500);
      }
    });
  }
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
  if (form.id === "vault-add") {
    const f = Object.fromEntries(new FormData(form));
    if (!f.site.trim() || !f.password) return;
    vaultSent = form.id;
    send("vaultAdd", { site: f.site, username: f.username, password: f.password, totp: f.totp });
    return;
  }
  if (form.id === "vault-card") {
    const f = Object.fromEntries(new FormData(form));
    if (!f.number.trim() || !f.expiry.trim()) return;
    vaultSent = form.id;
    send("vaultAddCard", { number: f.number, expiry: f.expiry, cvc: f.cvc, name: f.name });
    return;
  }
  if (form.id === "site-form") {
    const site = $("#site-input").value.trim();
    if (!site) return;
    siteSent = true;
    send("setSite", { site, level: $("#site-level").value });
    return;
  }
  if (form.id === "rform") return saveRoutineForm();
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

document.addEventListener("change", (e) => {
  const el = e.target;
  const row = el.closest(".site-row");
  const server = el.closest(".mcp-server")?.dataset.server;
  const saved = el.closest(".vault-row");
  if (saved && "vaultProfile" in el.dataset) send("vaultProfile", { id: saved.dataset.entry, profile: el.value ? Number(el.value) : null });
  else if (saved && "vaultPolicy" in el.dataset) send("vaultPolicy", { id: saved.dataset.entry, policy: el.value });
  else if (el.id === "vault-import") importPasswords(el);
  else if (el.closest("#rform") && el.name === "kind") showKindFields();
  else if ("rall" in el.dataset) send("routinePauseAll", { on: el.checked });
  else if ("rlogin" in el.dataset) send("routineAtLogin", { on: el.checked });
  else if (el.id === "outside-on") send("outsideOn", { on: el.checked });
  else if (server && "mcpOn" in el.dataset) send("mcpSet", { id: server, enabled: el.checked });
  else if (server && "mcpEvery" in el.dataset) send("mcpSet", { id: server, askEveryTime: el.checked });
  else if (server && el.dataset.mcpTool) send("mcpTool", { id: server, tool: el.dataset.mcpTool, on: el.checked });
  else if (row && el.tagName === "SELECT") send("setSite", { site: row.dataset.site, level: el.value });
  else if (el.closest(".switches") && el.type === "checkbox") send("setSwitch", { name: el.name, on: el.checked });
});

// Attached before the input's own listeners: while a menu is open it takes Enter, Tab, Esc
// and the arrows.
const composer = Composer.attach($("#input"), {
  post: (cmd, extra) => {
    composerOwner = composer;
    send(cmd, extra);
  },
  placement: "above",
  anchor: $("#composer"),
  commands: [{ name: "new", label: "New chat", run: () => send("newChat") }],
  extras: [
    { label: "New prompt…", run: () => openPromptForm() },
    { label: "Manage prompts", run: () => openManage() },
  ],
  onChange: fit,
});

// What a routine does: / and @ as in the composer.
const rcomposer = Composer.attach($("#rform textarea[name=prompt]"), {
  post: (cmd, extra) => {
    composerOwner = rcomposer;
    send(cmd, extra);
  },
  placement: "below",
});

$("#input").addEventListener("input", fit);
$("#target-picker").addEventListener("click", (e) => {
  e.stopPropagation();
  if (e.currentTarget.getAttribute("aria-expanded") === "true") closeMenu();
  else targetTabMenu();
});
$("#target-picker").addEventListener("keydown", (e) => {
  if (e.key !== "ArrowDown" || e.currentTarget.getAttribute("aria-expanded") === "true") return;
  e.preventDefault();
  targetTabMenu();
});
$("#menu").addEventListener("keydown", (e) => {
  if (!e.currentTarget.classList.contains("tab-choice-menu")) return;
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return;
  const items = [...e.currentTarget.querySelectorAll(".mi:not(:disabled)")];
  const index = items.indexOf(document.activeElement);
  const next = e.key === "Home" ? 0 : e.key === "End" ? items.length - 1
    : (index + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
  e.preventDefault();
  items[next]?.focus();
});
$("#input").addEventListener("mousedown", voiceEdit);
$("#input").addEventListener("scroll", () => {
  $("#ghost").scrollTop = $("#input").scrollTop;
});
holdToTalk($("#mic"), send);
$("#input").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit(MAC ? e.metaKey : e.ctrlKey, e.altKey);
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
$("#new-chat").addEventListener("click", () => send("newTask"));
// Esc stops the task the panel shows only while the panel has focus (the host's Esc otherwise
// goes to the task in the active tab).
window.addEventListener("focus", () => mode === "panel" && send("panelFocus", { on: true }));
window.addEventListener("blur", () => mode === "panel" && send("panelFocus", { on: false }));
$("#close").addEventListener("click", () => send("close"));
$("#stop").addEventListener("click", () => send("stop"));

// Enter answers yes to a question on screen, Esc no (or closes a menu). Esc also stops the
// agent while it works (the host catches it everywhere else).
document.addEventListener("keydown", (e) => {
  // Dictation first: Esc cancels it (the host usually takes Esc before us), any other key
  // during the countdown keeps the text for editing.
  if (e.key === "Escape" && (dictation.listening || dictation.counting)) {
    e.preventDefault();
    if (dictation.counting) voiceEdit();
    else send("voiceEscape");
    return;
  }
  if (!["Control", "Shift", "Alt", "Meta"].includes(e.key) && voiceEdit()) return;
  const choosingTab = $("#target-picker").getAttribute("aria-expanded") === "true";
  if ((e.key === "Escape" && !$("#menu").hidden) || (e.key === "Tab" && choosingTab)) {
    if (e.key === "Escape") e.preventDefault();
    closeMenu();
    if (choosingTab) $("#target-picker").focus();
    return;
  }
  if (e.key === "Escape" && sheet) {
    e.preventDefault();
    closeSheet();
    return;
  }
  if (e.key === "Escape" && rform) {
    e.preventDefault();
    closeRoutineForm();
    return;
  }
  if (rform && e.target.closest?.("#rsheet")) return;
  if (e.key === "Escape" && foldersView) {
    e.preventDefault();
    showFolders(false);
    return;
  }
  if (sheet && e.target.closest?.("#sheet")) return;
  const ask = state && state.ask;
  const typing = e.target.closest?.("textarea, input, select, #target-picker, .tab-choice-menu");
  if (ask && e.key === "Enter" && !typing && ask.buttons && ask.buttons.length && !ask.verifying) {
    e.preventDefault();
    send("approve", { id: ask.id, answer: ask.buttons[0].answer });
  } else if (e.key === "Escape" && ask && ask.kind === "handoff") {
    // A hand-off has no "No": Esc stops, as it does while the agent works.
    e.preventDefault();
    send("stop");
  } else if (e.key === "Escape" && ask) {
    e.preventDefault();
    send("approve", { id: ask.id, answer: "no" });
  } else if (e.key === "Escape" && sitesView && mode === "panel") {
    e.preventDefault();
    closeSites();
  } else if (e.key === "Escape" && toolsView && mode === "panel") {
    e.preventDefault();
    closeTools();
  } else if (e.key === "Escape" && outsideView && mode === "panel") {
    e.preventDefault();
    closeOutside();
  } else if (e.key === "Escape" && routinesView && mode === "panel") {
    e.preventDefault();
    closeRoutines();
  } else if (e.key === "Escape" && state && state.vault && !sitesView && !foldersView && mode === "panel") {
    e.preventDefault();
    send("vaultClose");
  } else if (e.key === "Escape" && state && state.phase !== "idle") {
    e.preventDefault();
    send("stop");
  }
});

$("#new-chat").innerHTML = I.plus;
$("#new-chat").title = "New task";
$("#new-chat").setAttribute("aria-label", "New task");
$("#close").innerHTML = I.x;
$("#close").title = `Close (${keyLabel("Ctrl+J")})`;
$("#chats").insertAdjacentHTML("beforeend", I.chev);
$("#send").innerHTML = I.up;
$("#send-more").innerHTML = I.chev;
$("#mic").innerHTML = I.mic;
renderVoice();
send("ready");
