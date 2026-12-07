// Ways into the agent from a web page: the selection pill (Ask · Summarise · Rewrite ·
// Translate · ⋯) and the card a quick action answers in (spec 22).
//
// Rust replaces every __ENTRY__ token with a random identifier and evaluates this file in the
// tab's main world once the page has loaded (http and https pages only), then calls
// window.<id>.<fn>(<json>) to draw. Like ui/agent-page.js it's one IIFE, safe to evaluate again
// (it installs window.__ENTRY__ once per document, non-enumerable), and every entry point is
// synchronous and returns plain JSON.
//
// The page script reports; the browser decides. When a selection settles (400 ms after the last
// change) it posts "__agent_entry:" + {t: "sel", seq, text, rect, editable, lang, cut} through
// the host channel (chrome.webview on Windows, window.ipc on macOS), or {t: "sel", seq, text: ""}
// once the selection is gone. The browser answers with pill({token, seq}) if the pill may show
// there. Clicks on the pill post {t: "act", token, act}; only real clicks (isTrusted) count.
// Nothing is reported for password or payment fields, for whitespace, or for selections inside
// the pill itself.
//
// The pill and card are drawn in a closed shadow root with every style reset, like the agent's
// pointer, so the page's CSS can't change them and they never move the page's layout.
(function () {
  "use strict";

  var NAME = "__ENTRY__";
  var VERSION = 1;
  var PREFIX = "__agent_entry:";
  var DEBOUNCE_MS = 400;
  /** Selections are cut to this many characters before they're reported. */
  var MAX_TEXT = 20000;
  var PAYMENT_RE = /\bcard ?(number|no|num|code)\b|\bcc ?(num|number|exp|csc|cvc|cvv)\b|\bcvc2?\b|\bcvv2?\b|\bccv\b|\bcsc\b|\bsecurity ?code\b|\bexpir|\bexp ?(date|month|year|mm|yy)\b|\bmm ?\/ ?yy\b|\biban\b/;
  var TEXT_TYPES = { "": 1, text: 1, search: 1, email: 1, url: 1, tel: 1, number: 1 };

  try {
    var had = Object.getOwnPropertyDescriptor(window, NAME);
    if (had && had.value && had.value.version === VERSION) return;
  } catch (e) {}

  var W = window, D = document;
  // The host channel, taken now so later changes to window don't redirect it.
  var post = (function () {
    try {
      var wv = W.chrome && W.chrome.webview;
      if (wv && typeof wv.postMessage === "function") return wv.postMessage.bind(wv);
    } catch (e) {}
    try {
      if (W.ipc && typeof W.ipc.postMessage === "function") return W.ipc.postMessage.bind(W.ipc);
    } catch (e) {}
    return null;
  })();
  function send(msg) {
    if (!post) return;
    try { post(PREFIX + JSON.stringify(msg)); } catch (e) {}
  }

  var st = {
    seq: 0,
    timer: 0,
    reported: "", // what was last reported, to send each change once
    sel: null, // the last reported selection: {seq, text, rect, editable, where}
    token: "",
    ui: null,
    lastDoc: null,
    inside: false, // the last mouse or key press was in the pill or card
    docs: typeof WeakSet === "function" ? new WeakSet() : null,
  };

  // ------------------------------------------------------------------ reading the selection
  function tagOf(el) { return el && el.tagName ? String(el.tagName).toLowerCase() : ""; }
  function attr(el, name) { try { return (el.getAttribute && el.getAttribute(name)) || ""; } catch (e) { return ""; } }

  function isTextField(el) {
    var t = tagOf(el);
    return t === "textarea" || (t === "input" && TEXT_TYPES.hasOwnProperty(String(el.type || "").toLowerCase()));
  }

  /** A password or payment field (the same rules as the agent's page script). */
  function isSecret(el) {
    if (!el || el.nodeType !== 1) return false;
    var t = tagOf(el);
    if (t === "input" && String(el.type).toLowerCase() === "password") return true;
    var ac = attr(el, "autocomplete").toLowerCase();
    if (/\b(current|new)-password\b/.test(ac) || /(^|\s)cc-/.test(ac)) return true;
    if (t !== "input" && t !== "textarea") return false;
    var hay = [attr(el, "name"), el.id, attr(el, "placeholder"), attr(el, "aria-label"), ac].join(" ").toLowerCase().replace(/[_\-.]+/g, " ");
    return PAYMENT_RE.test(hay);
  }

  function elementOf(node) { return node && (node.nodeType === 1 ? node : node.parentElement); }

  function editableAt(node) {
    var el = elementOf(node);
    return !!(el && el.isContentEditable);
  }

  /** The offset of a same-origin frame's viewport inside the top one. */
  function frameOffset(doc) {
    var x = 0, y = 0, win = doc.defaultView;
    try {
      while (win && win !== W && win.frameElement) {
        var fe = win.frameElement, r = fe.getBoundingClientRect();
        x += r.left + fe.clientLeft;
        y += r.top + fe.clientTop;
        win = win.parent;
      }
    } catch (e) {}
    return [x, y];
  }

  /** The deepest focused element, through same-origin frames and open shadow roots. */
  function focused(doc) {
    var el = doc.activeElement;
    for (var i = 0; el && i < 20; i++) {
      if ((tagOf(el) === "iframe" || tagOf(el) === "frame")) {
        var inner = null;
        try { inner = el.contentDocument; } catch (e) {}
        if (!inner) break;
        el = inner.activeElement;
      } else if (el.shadowRoot && el.shadowRoot.activeElement) {
        el = el.shadowRoot.activeElement;
      } else break;
    }
    return el;
  }

  function rectOf(r, doc) {
    var o = frameOffset(doc);
    return { x: Math.round(r.left + o[0]), y: Math.round(r.top + o[1]), w: Math.round(r.width), h: Math.round(r.height) };
  }

  /** The selection now: {text, rect, editable, where} or null. */
  function read() {
    var el = focused(D);
    if (el && st.ui && el === st.ui.host) return "ours";
    if (el && isTextField(el)) {
      if (isSecret(el)) return null;
      var s = el.selectionStart, e = el.selectionEnd;
      if (typeof s !== "number" || typeof e !== "number" || s === e) return null;
      var doc = el.ownerDocument;
      return { text: String(el.value).slice(s, e), rect: rectOf(el.getBoundingClientRect(), doc), editable: !el.readOnly && !el.disabled, where: { el: el, start: s, end: e } };
    }
    // The focused element's document, then the one whose selection changed last (a frame
    // isn't focused when its text is selected by script), then the page.
    var docs = [(el && el.ownerDocument) || D, st.lastDoc, D], doc2 = null, sel = null;
    for (var i = 0; i < docs.length && !doc2; i++) {
      var s1 = null;
      try { s1 = docs[i] && docs[i].getSelection(); } catch (e) {}
      if (s1 && s1.rangeCount && !s1.isCollapsed) { doc2 = docs[i]; sel = s1; }
    }
    if (!sel) return null;
    var range = sel.getRangeAt(0);
    var anchor = elementOf(sel.anchorNode);
    if (st.ui && anchor === st.ui.host) return "ours";
    if (anchor && isSecret(anchor)) return null;
    var rects = range.getClientRects(), box = range.getBoundingClientRect();
    if (!rects.length && !box.width && !box.height) return null;
    return { text: sel.toString(), rect: rectOf(box, doc2), editable: editableAt(range.commonAncestorContainer) && editableAt(sel.focusNode), where: { range: range.cloneRange(), doc: doc2 } };
  }

  function report() {
    st.timer = 0;
    var now = null;
    try { now = read(); } catch (e) {}
    if (now === "ours") return;
    var text = now ? now.text : "";
    if (!/\S/.test(text)) now = null;
    if (!now) {
      if (st.reported) {
        st.reported = "";
        st.sel = null;
        send({ t: "sel", seq: ++st.seq, text: "" });
      }
      return;
    }
    var cut = text.length > MAX_TEXT;
    if (cut) text = text.slice(0, MAX_TEXT);
    var key = text + "|" + now.rect.x + "," + now.rect.y + "," + now.rect.w + "," + now.rect.h + "|" + now.editable;
    if (key === st.reported) return;
    st.reported = key;
    st.sel = { seq: ++st.seq, text: text, rect: now.rect, editable: now.editable, where: now.where };
    var lang = "";
    try { lang = String(navigator.language || ""); } catch (e) {}
    send({ t: "sel", seq: st.seq, text: text, rect: now.rect, editable: now.editable, lang: lang, cut: cut });
  }

  function changed(e) {
    // A selection inside the pill's card (copying part of the answer) isn't the page's.
    var open = st.ui && st.ui.box.classList.contains("on");
    if (open && (st.inside || (e && e.target === st.ui.host))) return;
    if (open && read() !== "ours") hide(true);
    var t = e && e.target;
    if (t) st.lastDoc = t.nodeType === 9 ? t : t.ownerDocument || st.lastDoc;
    clearTimeout(st.timer);
    st.timer = setTimeout(report, DEBOUNCE_MS);
  }

  function watch(doc) {
    if (!doc || (st.docs && st.docs.has(doc))) return;
    if (st.docs) st.docs.add(doc);
    try {
      doc.addEventListener("selectionchange", changed, true);
      doc.addEventListener("select", changed, true);
      // A same-origin frame that loads later.
      doc.addEventListener("load", function (e) { if (tagOf(e.target) === "iframe") frame(e.target); }, true);
      Array.prototype.forEach.call(doc.querySelectorAll("iframe"), frame);
    } catch (e) {}
  }

  function frame(f) {
    var doc = null;
    try { doc = f.contentDocument; } catch (e) {}
    if (doc) watch(doc);
  }

  // ------------------------------------------------------------------ the pill and the card
  var HOST_STYLE = [
    ["all", "initial"], ["display", "block"], ["position", "fixed"], ["left", "0"], ["top", "0"], ["width", "0"], ["height", "0"],
    ["margin", "0"], ["padding", "0"], ["border", "0"], ["overflow", "visible"], ["z-index", "2147483647"],
    ["pointer-events", "none"], ["visibility", "visible"], ["opacity", "1"], ["transform", "none"], ["filter", "none"],
  ];
  var CSS = [
    ":host { " + HOST_STYLE.map(function (p) { return p[0] + ": " + p[1] + " !important;"; }).join(" ") + " }",
    ".b { position: fixed; display: none; flex-direction: column; gap: 6px; align-items: flex-start; pointer-events: none;",
    "  font: 500 13px/1.3 system-ui, -apple-system, 'Segoe UI', sans-serif; color: #1d1d22; letter-spacing: 0; text-align: left; }",
    ".b.on { display: flex; }",
    ".p, .c, .m { pointer-events: auto; background: #fff; border: 1px solid rgba(0,0,0,.12); box-shadow: 0 6px 20px rgba(20,20,40,.16), 0 1px 3px rgba(0,0,0,.08); }",
    ".p { display: flex; align-items: center; gap: 2px; padding: 3px; border-radius: 999px; }",
    "button { all: unset; box-sizing: border-box; font: inherit; color: inherit; cursor: default; padding: 5px 10px; border-radius: 999px; white-space: nowrap; }",
    "button:hover, button:focus-visible { background: rgba(110,90,230,.12); }",
    "button[disabled] { opacity: .45; }",
    ".p .ask { color: #5a3fd6; }",
    ".m { display: none; flex-direction: column; padding: 4px; border-radius: 10px; }",
    ".m.on { display: flex; }",
    ".m button { border-radius: 6px; }",
    ".c { display: none; flex-direction: column; gap: 8px; width: 340px; max-width: calc(100vw - 16px); padding: 10px 12px; border-radius: 12px; box-sizing: border-box; }",
    ".c.on { display: flex; }",
    ".t { font-weight: 600; font-size: 12px; color: #6b6b76; }",
    ".x { max-height: 240px; overflow: auto; white-space: pre-wrap; font-weight: 400; font-size: 13px; line-height: 1.45; user-select: text; -webkit-user-select: text; }",
    ".x.wait::after { content: '…'; color: #6b6b76; }",
    ".e { color: #c0362c; font-weight: 400; }",
    ".n { color: #6b6b76; font-weight: 400; font-size: 12px; }",
    ".k { display: flex; flex-wrap: wrap; gap: 4px; }",
    ".k button { border: 1px solid rgba(0,0,0,.12); padding: 4px 10px; }",
    "[hidden] { display: none !important; }",
    "@media (prefers-color-scheme: dark) {",
    "  .b { color: #ececf1; }",
    "  .p, .c, .m { background: #26262c; border-color: rgba(255,255,255,.14); }",
    "  .p .ask { color: #b9a8ff; } .t, .n, .x.wait::after { color: #a0a0ab; } .k button { border-color: rgba(255,255,255,.16); }",
    "}",
  ].join("\n");

  var PILL = [["ask", "Ask"], ["summarise", "Summarise"], ["rewrite", "Rewrite"], ["translate", "Translate"], ["more", "⋯"]];
  var MORE = [["explain", "Explain"], ["siteOff", "Don't show on this site"], ["off", "Don't show again"]];

  function button(act, label, cls) {
    var b = D.createElement("button");
    b.type = "button";
    b.setAttribute("data-act", act);
    if (cls) b.className = cls;
    b.textContent = label;
    return b;
  }

  function el(tag, cls) {
    var e = D.createElement(tag);
    e.className = cls;
    return e;
  }

  // Built with DOM calls (no innerHTML, for Trusted Types pages) and styled with a constructed
  // stylesheet (not subject to the page's style-src CSP).
  function ui() {
    if (st.ui && st.ui.host.isConnected) return st.ui;
    if (st.ui) return st.ui; // built, but taken off the page: put back when drawn
    var host = D.createElement("div");
    HOST_STYLE.forEach(function (p) { host.style.setProperty(p[0], p[1], "important"); });
    var root = host.attachShadow({ mode: "closed" });
    var done = false;
    try {
      if (W.CSSStyleSheet && "adoptedStyleSheets" in root) {
        var sheet = new W.CSSStyleSheet();
        sheet.replaceSync(CSS);
        root.adoptedStyleSheets = [sheet];
        done = true;
      }
    } catch (e) {}
    if (!done) { var s = D.createElement("style"); s.textContent = CSS; root.appendChild(s); }
    var box = el("div", "b"), pill = el("div", "p"), more = el("div", "m"), card = el("div", "c");
    box.setAttribute("role", "toolbar");
    box.setAttribute("aria-label", "Selected text");
    PILL.forEach(function (p) { pill.appendChild(button(p[0], p[1], p[0] === "ask" ? "ask" : "")); });
    pill.lastChild.setAttribute("aria-label", "More");
    MORE.forEach(function (p) { more.appendChild(button(p[0], p[1])); });
    var title = el("div", "t"), text = el("div", "x"), error = el("div", "e"), note = el("div", "n"), keys = el("div", "k");
    [title, text, error, note, keys].forEach(function (c) { card.appendChild(c); });
    box.appendChild(pill);
    box.appendChild(more);
    box.appendChild(card);
    root.appendChild(box);
    // Pressing a button mustn't take the page's selection away.
    root.addEventListener("mousedown", function (e) { if (e.target && e.target.closest && e.target.closest("button")) e.preventDefault(); }, true);
    root.addEventListener("click", clicked, true);
    st.ui = { host: host, root: root, box: box, pill: pill, more: more, card: card, title: title, text: text, error: error, note: note, keys: keys, answer: "", rewrite: false, below: false };
    return st.ui;
  }

  function place() {
    var u = st.ui, r = st.sel && st.sel.rect;
    if (!u || !r) return;
    var w = u.box.offsetWidth, h = u.box.offsetHeight;
    var vw = W.innerWidth, vh = W.innerHeight, gap = 8;
    var above = r.y - h - gap, below = r.y + r.h + gap;
    var roomAbove = above >= 4, roomBelow = below + h <= vh - 4;
    // The pill alone sits above the selection; with a card it goes below (so a streaming answer
    // grows away from the selection instead of pushing the pill around).
    var top = u.below ? (roomBelow ? below : roomAbove ? above : Math.max(4, vh - h - 4)) : (roomAbove ? above : roomBelow ? below : 4);
    var left = Math.min(Math.max(8, r.x + r.w / 2 - w / 2), Math.max(8, vw - w - 8));
    u.box.style.left = Math.round(left) + "px";
    u.box.style.top = Math.round(Math.min(Math.max(4, top), Math.max(4, vh - 4 - Math.min(h, vh)))) + "px";
  }

  function pill(a) {
    if (!st.sel || a.seq !== st.sel.seq) return { ok: true, shown: false };
    if (typeof a.token !== "string" || !a.token) return { ok: false, error: "Give the pill's token." };
    var u = ui();
    if (!u.host.isConnected || D.documentElement.lastElementChild !== u.host) D.documentElement.appendChild(u.host);
    st.token = a.token;
    u.pill.querySelector('[data-act="rewrite"]').hidden = !st.sel.editable;
    u.more.classList.remove("on");
    u.card.classList.remove("on");
    u.below = false;
    u.box.classList.add("on");
    place();
    return { ok: true, shown: true };
  }

  /**
   * The quick action's answer: {token, title, text, done, error, note, rewrite}. Called as it
   * streams; the buttons work once it's done.
   */
  function card(a) {
    var u = st.ui;
    if (!u || !a.token || a.token !== st.token || !u.box.classList.contains("on")) return { ok: true, shown: false };
    u.more.classList.remove("on");
    u.card.classList.add("on");
    u.below = true;
    u.title.textContent = String(a.title || "");
    u.answer = String(a.text || "");
    u.text.textContent = u.answer;
    u.text.classList.toggle("wait", !a.done && !a.error);
    u.error.textContent = String(a.error || "");
    u.error.hidden = !a.error;
    u.note.textContent = String(a.note || "");
    u.note.hidden = !a.note;
    u.rewrite = !!a.rewrite && !!(st.sel && st.sel.editable);
    while (u.keys.firstChild) u.keys.removeChild(u.keys.firstChild);
    var keys = u.rewrite ? [["replace", "Replace"], ["copy", "Copy"], ["shorter", "Shorter"], ["formal", "More formal"]] : [["copy", "Copy"], ["continue", "Continue in chat"]];
    keys.forEach(function (k) {
      var b = button(k[0], k[1]);
      if (!a.done || (!u.answer && k[0] !== "continue")) b.disabled = true;
      u.keys.appendChild(b);
    });
    place();
    return { ok: true, shown: true };
  }

  function hide(tell) {
    var u = st.ui;
    st.inside = false;
    if (!u || !u.box.classList.contains("on")) return { ok: true };
    u.box.classList.remove("on");
    u.more.classList.remove("on");
    u.card.classList.remove("on");
    if (tell && st.token) send({ t: "closed", token: st.token });
    st.token = "";
    return { ok: true };
  }

  function clicked(e) {
    var b = e.target && e.target.closest ? e.target.closest("button") : null;
    if (!b || b.disabled || !e.isTrusted || !st.token) return;
    var act = b.getAttribute("data-act"), u = st.ui;
    if (act === "more") {
      u.more.classList.toggle("on");
      place();
      return;
    }
    if (act === "copy") return copy(u.answer);
    if (act === "replace") {
      if (!replace(u.answer)) {
        u.error.textContent = "The text changed; select it again.";
        u.error.hidden = false;
        return;
      }
      send({ t: "act", token: st.token, act: "replace" });
      st.token = "";
      return hide(false);
    }
    send({ t: "act", token: st.token, act: act });
    if (act === "ask" || act === "continue" || act === "siteOff" || act === "off") {
      st.token = "";
      hide(false);
    }
  }

  function copy(text) {
    var done = function () {
      var b = st.ui.keys.querySelector('[data-act="copy"]');
      if (b) { b.textContent = "Copied"; setTimeout(function () { b.textContent = "Copy"; }, 1200); }
    };
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done, function () { if (copyByHand(text)) done(); });
        return;
      }
    } catch (e) {}
    if (copyByHand(text)) done();
  }

  // Some pages' permissions policy blocks the clipboard API; a textarea inside the shadow root
  // and the copy command still work (it's a user gesture).
  function copyByHand(text) {
    var u = st.ui, t = D.createElement("textarea");
    t.value = text;
    t.style.setProperty("position", "fixed");
    t.style.setProperty("opacity", "0");
    u.root.appendChild(t);
    var ok = false;
    try { t.select(); ok = D.execCommand("copy"); } catch (e) {}
    u.root.removeChild(t);
    return ok;
  }

  /**
   * Puts the rewrite where the selection was, as the user's own edit: the field gets the same
   * selection back and insertText replaces it, so Ctrl+Z undoes it. Only if that text is still
   * there.
   */
  function replace(text) {
    var s = st.sel;
    if (!s || !s.editable || !text) return false;
    var w = s.where;
    try {
      if (w.el) {
        var f = w.el;
        if (!f.isConnected || f.readOnly || f.disabled || String(f.value).slice(w.start, w.end) !== s.text) return false;
        f.focus();
        f.setSelectionRange(w.start, w.end);
        return f.ownerDocument.execCommand("insertText", false, text);
      }
      var r = w.range, doc = w.doc;
      if (!r || r.toString() !== s.text || !editableAt(r.commonAncestorContainer)) return false;
      var host = elementOf(r.commonAncestorContainer);
      while (host && host.parentElement && host.parentElement.isContentEditable) host = host.parentElement;
      if (host && host.focus) host.focus();
      var sel = doc.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      return doc.execCommand("insertText", false, text);
    } catch (e) {
      return false;
    }
  }

  /** The selection right now, for Ctrl+Shift+J (Ask without the pill). */
  function current() {
    var now = null;
    try { now = read(); } catch (e) {}
    if (!now || now === "ours" || !/\S/.test(now.text)) return { ok: true, text: "" };
    var text = now.text, cut = text.length > MAX_TEXT;
    return { ok: true, text: cut ? text.slice(0, MAX_TEXT) : text, editable: now.editable, cut: cut };
  }

  function entry(fn) {
    return function (a) {
      try {
        return fn(a && typeof a === "object" ? a : {});
      } catch (e) {
        return { ok: false, error: "Something went wrong on the page: " + String((e && e.message) || e).slice(0, 200) };
      }
    };
  }

  var api = Object.freeze({
    version: VERSION,
    pill: entry(pill),
    card: entry(card),
    hide: entry(function () { return hide(false); }),
    current: entry(current),
  });
  try {
    watch(D);
    var inside = function (e) { st.inside = !!st.ui && e.target === st.ui.host; };
    W.addEventListener("mousedown", inside, true);
    W.addEventListener("keydown", inside, true);
    W.addEventListener("scroll", function (e) { if (!st.ui || e.target !== st.ui.host) hide(true); }, { capture: true, passive: true });
    W.addEventListener("keydown", function (e) { if (e.key === "Escape" && st.ui && st.ui.box.classList.contains("on")) hide(true); }, true);
    W.addEventListener("resize", function () { hide(true); }, { passive: true });
  } catch (e) {}
  try {
    Object.defineProperty(window, NAME, { value: api, configurable: true, enumerable: false, writable: false });
  } catch (e) {}
})();
