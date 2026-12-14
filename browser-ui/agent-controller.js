import { connectSurface, post } from "./bridge";
import { createAgentControls } from "./agent-controls.js";
import { attachComposer } from "./composer-view.js";
import { createMenu } from "./menu.js";

export default function initialize({ panel, setModels, transcript, dock, report, prompts, routineSheet, routines, setup, memory }, connectView) {
  // The agent's page: the sidebar or the dock (a small card
  // over the page while the agent works with the panel closed). The host decides which.
  //
  // The host sends {type:"state", mode:"panel"|"dock", chromeColor, maximized, setup, provider, models, effort, efforts,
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
  // window {action} | agentWidth {width?} | newTask | focusTask {id} | stopTask {id} | backgroundTask {id} | stopAll | openTasks (dock) | panelFocus {on} |
  // approve {id, answer:"once"|"task"|"always"|"never"|"no"} | undo {id} | setup {provider, key} |
  // signIn | cancelSignIn | changeProvider | closeSetup | useProvider {provider} | forget {provider} |
  // chooseModel {model} | effort {effort} | newChat | openChat {id} | deleteChat {id} |
  // deleteAllChats | keepChats {keep} | continue {chat} | close | open | showMe | openLink {url} |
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
  // vaultImport {text} | vaultRemove {id} | vaultPolicy {id, policy} | routineSave {id?, row?, draft:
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

  const send = (cmd, extra = {}) => post({ cmd, ...extra });
  const $ = (sel) => document.querySelector(sel);
  const syncControls = createAgentControls($("#panel"));
  const MAC = /^Mac/.test(navigator.platform);

  const I = {
    plus: '<svg viewBox="0 0 16 16"><path d="M8 3.25v9.5M3.25 8h9.5"/></svg>',
    x: '<svg viewBox="0 0 16 16"><path d="M4.25 4.25l7.5 7.5M11.75 4.25l-7.5 7.5"/></svg>',
    chev: '<svg viewBox="0 0 16 16"><path d="M5.25 6.75L8 9.5l2.75-2.75"/></svg>',
    right: '<svg viewBox="0 0 16 16"><path d="M6.25 3.5L10.75 8l-4.5 4.5"/></svg>',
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
  };

  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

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

  // ------------------------------------------------------------------ transcript

  function fileBlock(row) {
    const data = row.research;
    if (!data) return { id: row.id, file: row, known: state.files?.some((f) => f.id === row.file) };
    const canOpen = (state.files || []).some((file) => file.id === data.file && file.open);
    return { id: row.id, data, canOpen, markdown: rich(data.markdown || "") };
  }

  function proposalDraft(row) {
    try { return JSON.parse(row.detail) || {}; } catch { return {}; }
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
          ? `${metrics.modelTurns} model turns · ~${metrics.estimatedContextTokens.toLocaleString()} input tokens total · ${(metrics.providerWaitMs / 1000).toFixed(1)} s provider wait · ${(metrics.toolExecutionMs / 1000).toFixed(1)} s in tools`
          : "";
        const body = group.map((row) => row.kind === "file" ? fileBlock(row) : { id: row.id, step: row, workersOpen: fanOpen.has(row.id) });
        blocks.push({ key, kind: "steps", folded: isFolded, active, stats, label: `${n} ${n === 1 ? "step" : "steps"}${secs}`, body });
        continue;
      }
      const key = `r${r.id}`;
      if (r.kind === "user") blocks.push({ key, kind: "user", id: r.id, text: r.text, chips: s.chips?.[r.id] || [] });
      else if (r.kind === "proposal") blocks.push({ key, kind: "proposal", row: r, draft: proposalDraft(r) });
      else if (r.kind === "quiet") blocks.push({ key, kind: "quiet", id: r.id, text: r.text, detail: r.detail, open: quietOpen.has(r.id) });
      else if (r.kind === "text") blocks.push({ key, kind: "message", body: rich(r.text) });
      else if (r.kind === "note" && r.detail) {
        blocks.push({ key, kind: "note", id: r.id, text: r.text, detail: r.detail, open: shown.has(r.id) });
      } else if (r.kind === "file") blocks.push({ key, kind: "file", file: fileBlock(r) });
      else blocks.push({ key, kind: "info", row: r });
    }
    if (s.ask) blocks.push({ key: `ask${s.ask.id}`, kind: "ask", ask: s.ask });
    else if (s.paused) blocks.push({ key: "paused", kind: "paused", paused: s.paused, background: s.task?.canBackground });
    if (s.phase === "thinking") {
      if (s.live.text) blocks.push({ key: "live", kind: "message", body: rich(s.live.text), enter: false });
      else blocks.push({ key: "live-wait", kind: "thinking", text: s.live.note || s.live.tool || "Thinking" });
    }
    transcript.render(blocks);
  }

  function toggleTranscript(kind, id, open) {
    if (kind === "workers") {
      if (open) fanOpen.add(id);
      else fanOpen.delete(id);
    } else if (kind === "steps") {
      (open ? unfolded : folded).add(id);
      (open ? folded : unfolded).delete(id);
    } else {
      const target = kind === "note" ? shown : quietOpen;
      if (open) target.add(id);
      else target.delete(id);
    }
    render();
  }

  // ------------------------------------------------------------------ setup

  function renderSetup() {
    setup.render(state.setup, setupChoice);
  }

  function chooseSetup(provider) {
    setupChoice = provider;
    render();
  }

  // ------------------------------------------------------------------ memory

  function renderMemory() {
    memory.render(state.memory);
  }

  // ------------------------------------------------------------------ site notes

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

  function closeSites() {
    sitesView = false;
    render();
    $("#input")?.focus();
  }

  // ------------------------------------------------------------------ other apps (21)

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
  function fileMenu(anchor, id) {
    const f = (state.files || []).find((f) => f.id === id);
    if (!f) return;
    const items = [];
    if (f.open) items.push({ label: "Open", icon: I.open, run: () => send("openFile", { id }) });
    items.push({ label: "Show in folder", icon: I.folder, run: () => send("showFile", { id }) });
    openMenu(anchor, items);
  }

  // ------------------------------------------------------------------ sign-ins the agent can use (15)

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
    if (!notes || (noteWaiting && s.notes.saved === noteWaiting)) {
      noteEdit = null;
      noteWaiting = 0;
    }
    const noteError = notes && noteWaiting && s.notes.failed === noteWaiting ? s.notes.error : "";
    const title = setup ? "Agent" : sites ? "Site permissions" : tools ? "Tools and connections" : outside ? "Other apps"
      : folders ? "Files" : routines ? "Routines" : vault ? "Sign-ins" : memory ? "Memory" : notes ? "Site notes" : "";
    if (tools && !s.mcp?.error) {
      if (serverSent) addKind = "";
      if (googleSent) googleSetup = false;
    }
    panel.render(s, { title, sites, tools, outside, folders, vault, notes, noteEdit, noteError, addKind, googleSetup, openServer });
    renderRoutineForm();
    $("#setup").hidden = !setup;
    $("#routines").hidden = !routines;
    $("#memory").hidden = !memory;
    $("#transcript").hidden = !!title;
    if ($("#target-picker").hidden && $("#target-picker").getAttribute("aria-expanded") === "true") closeMenu();
    if (setup) return renderSetup();
    if (routines) return renderRoutines();
    if (memory) return renderMemory();
    // Leave unsaved fields intact on rejected changes. Never put credentials in a snapshot.
    if (sites) {
      if (siteSent && !s.siteError) $("#site-input").value = "";
      siteSent = false;
    }
    if (tools) {
      if (!s.mcp?.error) {
        if (serverSent) { $("#mcp-remote").reset(); $("#mcp-local").reset(); }
        if (googleSent) $("#google-setup").reset();
      }
      serverSent = googleSent = false;
    }
    if (vault) {
      if (vaultSent && !s.vault.error) $(`#${vaultSent}`).reset();
      vaultSent = "";
      // Show the saved policy until the host confirms a pending verification.
      const selectors = $("#vault-list").querySelectorAll("[data-vault-policy]");
      selectors.forEach((select, index) => { select.value = s.vault.entries[index].policy; });
    }
    if (title) return;
    renderTranscript();

    updateContext();
    renderSheet();
    panel.updateInput($("#input").value);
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
    panel.updateInput(input.value);
  }

  function updateContext() {
    panel.updateContext({ target: targetTab, entry: targetTabEntry(), research: researchNext, history: historyChipOn(), note: historyNote });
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
    }
    send(now && !background && state && state.phase !== "idle" ? "sendNow" : "send", extra);
    composer.clear();
    historyOn = null;
    historyNote = false;
    fit();
    if (state) updateContext();
  }

  const historyChipOn = () => (historyOn === null ? !!(state && state.historyAuto) : historyOn);

  function toggleHistory() {
    historyOn = !historyChipOn();
    if (historyOn && !state.historyTold && !historyNote) {
      historyNote = true;
      send("historyTold");
    }
    updateContext();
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
    prompts.render(sheet, state?.prompts || [], fresh);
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
    openMenu($("#send-more"), items.map(({ run, ...item }) => ({
      ...item,
      run() {
        run();
        $("#input").focus();
      },
    })));
  }

  // ------------------------------------------------------------------ voice

  const dictation = dictationField({ field: $("#input"), ghost: $("#ghost"), changed: fit, submit });

  function renderVoice() {
    const m = voice;
    const on = dictation.listening;
    const key = m?.key || (MAC ? "⌃Space" : "Ctrl+Space");
    const title = on ? `Stop listening (${key})` : `Hold to talk (${key}), or click`;
    panel.updateVoice({ on, title, status: dictationStatus(m) });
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
    dock.render(state);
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
    routines.render(state.routines || { list: [] });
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
    $("#rform").reset();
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
    report.update(draft.report === "every" ? "every" : "changes");
    const models = (state && state.models) || [];
    const current = models.find((m) => state.provider && m.id === state.provider.model);
    setModels(models, current?.label);
    rfield("model").value = models.some((m) => m.id === draft.model) ? draft.model : "";
    $("#rform-title").textContent = id ? "Edit routine" : "New routine";
    $('#rform button[type="submit"]').textContent = row ? "Create" : "Save";
    $("#rform .perr").textContent = "";
    showKindFields();
    routineSheet.show(true);
    syncControls();
    rfield("name").focus();
  }

  function closeRoutineForm() {
    rform = null;
    rcomposer.close();
    routineSheet.show(false);
  }

  const KIND_FIELDS = { once: ["date", "at"], every: ["minutes"], daily: ["at"], weekdays: ["at"], weekly: ["at", "days"], trigger: ["url", "watch", "check"] };
  function showKindFields() {
    const want = KIND_FIELDS[rfield("kind").value] || [];
    for (const field of $("#rform").querySelectorAll("[data-k]")) {
      field.hidden = !want.includes(field.dataset.k);
      const control = field.matches("fieldset") ? field : field.querySelector("input");
      control.disabled = field.hidden;
    }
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
    const reportMode = report.selected();
    return { name: rfield("name").value.trim(), prompt: rfield("prompt").value.trim(), schedule, report: reportMode, provider: (state.provider && state.provider.id) || "", model: rfield("model").value };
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
    openRoutineForm({ row: id, draft: proposalDraft(r) });
  }

  // ------------------------------------------------------------------ menus

  const menuView = createMenu($("#menu"), "agent", { checkIcon: I.check, deleteIcon: I.x });

  let menuAnchor;
  function positionMenu() {
    if (!menuAnchor) return;
    const menu = $("#menu");
    const r = menuAnchor.getBoundingClientRect();
    const above = r.top - 14;
    const below = innerHeight - r.bottom - 14;
    menu.style.maxHeight = `min(70vh, ${Math.max(above, below)}px)`;
    const top = below >= menu.offsetHeight || below >= above ? r.bottom + 6 : r.top - 6 - menu.offsetHeight;
    menu.style.left = `${Math.max(8, Math.min(r.left, innerWidth - menu.offsetWidth - 8))}px`;
    menu.style.top = `${Math.max(8, top)}px`;
  }
  window.addEventListener("resize", positionMenu);
  $("#menu").addEventListener("focusin", (e) => {
    if (e.target.matches(".mi:focus-visible")) e.target.scrollIntoView({ block: "nearest" });
  });

  function openMenu(anchor, items, revealChat) {
    const menu = $("#menu");
    const choosingTab = anchor.id === "target-picker";
    $("#target-picker").setAttribute("aria-expanded", choosingTab);
    menu.classList.toggle("tab-choice-menu", choosingTab);
    menu.hidden = false;
    menuView.show(items, closeMenu);
    menuAnchor = anchor;
    positionMenu();
    menu.scrollTop = 0;
    const reveal = revealChat && menu.querySelector(`[data-del="${revealChat}"]`)?.closest(".mi-row").querySelector(".mi");
    const checked = choosingTab && menu.querySelector('.mi[aria-checked="true"]:not(:disabled)');
    const first = reveal || checked || menu.querySelector(".mi:not(:disabled)");
    first?.focus({ preventScroll: true });
    first?.scrollIntoView({ block: "nearest" });
  }

  function closeMenu() {
    menuAnchor = null;
    $("#menu").hidden = true;
    menuView.clear();
    $("#target-picker").setAttribute("aria-expanded", "false");
  }

  function targetTabMenu() {
    const button = $("#target-picker");
    const pick = (id) => {
      targetTab = id;
      updateContext();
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

  function effortItems() {
    return state.efforts.map((effort) => ({
      label: effort[0].toUpperCase() + effort.slice(1), on: effort === state.effort,
      run: () => send("effort", { effort }),
    }));
  }

  function openSites() {
    closeVault();
    sitesView = true;
    toolsView = outsideView = false;
    render();
  }

  function panelMenu(anchor) {
    if (!$("#menu").hidden) return closeMenu();
    const research = { label: "Research", sub: RESEARCH_SUB, on: researchNext, icon: I.read, run: () => {
      researchNext = !researchNext;
      updateContext();
    } };
    const sites = { label: "Site permissions…", icon: I.shield, run: openSites };
    switch (anchor.id) {
      case "target-picker": return targetTabMenu();
      case "send-more": return sendMenu();
      case "chats":
        allChats = false;
        return chatsMenu();
      case "model": {
        const items = [{ heading: "Model" }];
        for (const model of state.models) {
          items.push({ label: model.label, on: model.id === state.provider?.model, run: () => send("chooseModel", { model: model.id }) });
        }
        if (state.effort) items.push("-", { heading: "Effort" }, ...effortItems());
        return openMenu(anchor, items);
      }
      case "effort": return openMenu(anchor, [{ heading: "Effort" }, ...effortItems()]);
      case "access": return openMenu(anchor, [
        { heading: "Clicking and typing on pages" },
        { label: "Auto", sub: "Follow your site permissions. Ask on new sites.", on: state.switches?.act !== false,
          run: () => send("setSwitch", { name: "act", on: true }) },
        { label: "Read only", sub: "Disable clicks and typing on all sites.", on: state.switches?.act === false,
          run: () => send("setSwitch", { name: "act", on: false }) },
        "-", sites,
      ]);
      case "agent-options": return openMenu(anchor, [
        { label: "Saved prompts", icon: I.note, run: openManage },
        { label: "Routines", icon: I.clock, run: openRoutines },
        { label: "Memory", icon: I.bubble, run: () => send("memoryOpen") },
      ]);
      case "add-context": return openMenu(anchor, [
        { label: "Mention a tab or bookmark", icon: I.tab, run: () => insertTrigger("@") },
        { label: "Use a saved prompt", icon: I.note, disabled: !!$("#input").value, run: () => insertTrigger("/") },
        { label: "Files the agent can use", icon: I.folder, run: () => showFolders(true) },
      ]);
      case "agent-settings": return settingsMenu(anchor, research, sites);
    }
  }

  function settingsMenu(anchor, research, sites) {
    const items = [research];
    items.push("-", { label: "Use recent history automatically", on: !!state.historyAuto, icon: I.history, run: () => send("historyAuto", { on: !state.historyAuto }) });
    items.push("-", sites);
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
    openMenu(anchor, items);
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
  function chatsMenu(revealChat) {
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
          delId: t.chatId,
          del: () => {
            if (!running(t)) return send("deleteChat", { id: t.chatId });
            openMenu($("#chats"), [
              { heading: `Stop and delete “${t.title}”? This can't be undone.` },
              { label: "Cancel", run: () => chatsMenu(t.chatId) },
              { label: "Stop and delete", icon: I.x, run: () => send("stopAndDeleteTask", { id: t.id, chat: t.chatId }) },
            ]);
          },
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
          chatsMenu(history[shown.length].id);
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
    openMenu($("#chats"), items, revealChat);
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
    syncControls();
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

  connectSurface((msg) => {
    if (msg && msg.type === "state") {
      state = msg;
      document.documentElement.style.setProperty("--chrome-background", msg.chromeColor || "");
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
    else if (d.act === "continue") send("continue", { chat: state.chat.id });
    else if (d.answer) send("approve", { id: Number(el.closest("[data-ask]").dataset.ask), answer: d.answer });
    else if (d.fanOpen) send("focusTask", { id: Number(d.fanOpen) });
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
    else if (d.act === "forgetAll") confirmForget(el);
    else if (d.link) {
      if (d.link === "#setup") send("changeProvider");
      else if (d.link === "#google") {
        openTools();
        const g = googleServer();
        if (!(g && g.google && g.google.clientSet)) showGoogleSetup();
      } else send("openLink", { url: d.link });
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
    else if (d.act === "openRoutines") openRoutines();
    else if (d.act === "closeRoutines") closeRoutines(); else if (d.pact) promptAction(d.pact, el);
    else if (d.detach) send("detach", { id: Number(d.detach) });
    else if (d.researchOff != null) {
      researchNext = false;
      updateContext();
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
    if (saved && "vaultPolicy" in el.dataset) send("vaultPolicy", { id: saved.dataset.entry, policy: el.value });
    else if (el.id === "vault-import") importPasswords(el);
    else if (el.closest("#rform") && el.name === "kind") showKindFields();
    else if (el.id === "outside-on") send("outsideOn", { on: el.checked });
    else if (server && "mcpOn" in el.dataset) send("mcpSet", { id: server, enabled: el.checked });
    else if (server && "mcpEvery" in el.dataset) send("mcpSet", { id: server, askEveryTime: el.checked });
    else if (server && el.dataset.mcpTool) send("mcpTool", { id: server, tool: el.dataset.mcpTool, on: el.checked });
    else if (row && el.tagName === "SELECT") send("setSite", { site: row.dataset.site, level: el.value });
    else if (el.closest(".switches") && el.type === "checkbox") send("setSwitch", { name: el.name, on: el.checked });
  });

  // Attached before the input's own listeners: while a menu is open it takes Enter, Tab, Esc
  // and the arrows.
  const composer = attachComposer($("#input"), {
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
  const rcomposer = attachComposer($("#rform textarea[name=prompt]"), {
    post: (cmd, extra) => {
      composerOwner = rcomposer;
      send(cmd, extra);
    },
    placement: "below",
    portal: $("#rsheet"),
  });

  $("#input").addEventListener("input", fit);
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
  // Esc stops the task the panel shows only while the panel has focus (the host's Esc otherwise
  // goes to the task in the active tab).
  window.addEventListener("focus", () => mode === "panel" && send("panelFocus", { on: true }));
  window.addEventListener("blur", () => mode === "panel" && send("panelFocus", { on: false }));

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
    // Let the open select consume Escape before dismissing its parent view or sheet.
    if (e.key === "Escape" && $('.agent-select[aria-expanded="true"]')) return;
    const choosingTab = $("#target-picker").getAttribute("aria-expanded") === "true";
    if ((e.key === "Escape" && !$("#menu").hidden) || (e.key === "Tab" && choosingTab)) {
      if (e.key === "Escape") e.preventDefault();
      closeMenu();
      if (choosingTab) $("#target-picker").focus();
      return;
    }
    if (e.target.closest?.("#menu")) return;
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
    if (rform || sheet) return;
    if (e.key === "Escape" && foldersView) {
      e.preventDefault();
      showFolders(false);
      return;
    }
    // An open settings view can hide a pending question without resolving it.
    const ask = mode === "panel" && $("#transcript").hidden ? null : state?.ask;
    // Only use the default answer when nothing is focused. A focused control (including
    // “Not now”) must handle Enter itself, just as it handles a click.
    if (ask && e.key === "Enter" && e.target === document.body && !e.defaultPrevented
        && !e.isComposing && !e.repeat && ask.buttons?.length && !ask.verifying) {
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

  function insertTrigger(trigger) {
    const field = $("#input");
    field.focus();
    const prefix = /\S$/.test(field.value.slice(0, field.selectionStart)) ? " " : "";
    field.setRangeText(prefix + trigger, field.selectionStart, field.selectionEnd, "end");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }

  connectView({ icons: I, mac: MAC, toggle: toggleTranscript, send, closeSheet, closeRoutineForm, chooseSetup, menu: panelMenu, toggleHistory });
  renderVoice();
  send("ready");
  for (const [key, get] of Object.entries({
    state: () => state,
  })) Object.defineProperty(window, key, { get, configurable: true });
  Object.assign(window, { send });
}
