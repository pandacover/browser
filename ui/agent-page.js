// The page side of the browser's AI agent: read the page, find things on it and act on them.
//
// Rust reads this file, replaces every __AGENT__ token with a random identifier and evaluates
//   <this file>\n;window.<id>.<fn>(<json args>)
// in the tab's main world (WebView2 ExecuteScript / WKWebView evaluateJavaScript). The engine
// returns the last expression's value as JSON and does not wait for promises, so every entry
// point is synchronous, returns plain JSON data ({ok:true, ...} or {ok:false, error}) and never
// throws. The file is one IIFE with nothing declared at the top level, so evaluating it again on
// every call is harmless: it installs window.__AGENT__ once per document (non-enumerable) and
// leaves it alone after that unless VERSION changed, so element refs survive between calls.
//
// Page content is untrusted data: nothing read from the page is ever evaluated, and the only
// thing added to window is window.__AGENT__. Elements are remembered through a WeakMap and
// WeakRefs (no attributes are written to the page), and the ref table is capped.
//
// File pickers: the agent can't use the system's file picker, so while it acts (from `locate`
// or `focusEditable` until `pickerCheck`, at most a few seconds) a click that would open one is
// stopped and remembered, and the agent is told to use upload_file. That takes a capture click
// listener on window and wrapping HTMLInputElement.prototype.click and showPicker, which pass
// straight through at any other time.
(function () {
  "use strict";

  var NAME = "__AGENT__";
  var VERSION = 1;

  // Words that make a button or link "sensitive": Rust asks the user before acting on these.
  // Matched case-insensitively as whole words (spaces match any whitespace), English only.
  var SENSITIVE_WORDS = [
    ["purchase", ["buy", "pay", "purchase", "order", "checkout", "check out", "place order", "book now", "subscribe", "donate", "transfer"]],
    ["delete", ["delete", "remove", "discard", "cancel subscription", "close account"]],
    ["send", ["send", "post", "publish", "submit", "reply", "tweet", "share"]],
  ];
  // Field names, ids, labels and placeholders that mean a payment field (after lower-casing and
  // turning "_", "-" and "." into spaces). autocomplete="cc-*" always counts too.
  var PAYMENT_RE = /\bcard ?(number|no|num|code)\b|\bcc ?(num|number|exp|csc|cvc|cvv)\b|\bcvc2?\b|\bcvv2?\b|\bccv\b|\bcsc\b|\bsecurity ?code\b|\bexpir|\bexp ?(date|month|year|mm|yy)\b|\bmm ?\/ ?yy\b|\biban\b/;

  var ERR = {
    noRef: "Give the ref of an element from the last page read.",
    gone: "That element is no longer on the page. Read the page again.",
    goneTwin: "That element is no longer on the page.",
    notVisible: "That element is hidden on the page right now. Read the page again.",
    hiddenTwin: "That element is hidden on the page right now.",
    password: "The agent never types into password fields.",
    passwordTouch: "The agent never touches password fields.",
    disabled: "That element is disabled.",
    notEditable: "That element doesn't accept text.",
    readOnly: "That field is read-only.",
    notSelect: "That element is not a dropdown list (<select>). Click it and pick an option instead.",
    noChoice: "Give the value or the label of the option to choose.",
    noOption: "No option in that list matches.",
    optionDisabled: "That option is disabled.",
    badKey: "That key isn't supported. Use Enter, Escape, Tab, an arrow key, PageUp, PageDown, Home, End, Backspace, Delete, Space or a single character.",
    badDirection: "Scroll with a direction of \"up\", \"down\", \"top\" or \"bottom\", or give a ref.",
    emptyQuery: "Give some text to look for.",
    badCursor: "That isn't a cursor read_page gave. Read the page again without from.",
    noList: "There's no list or table here. Read the page, or give within: a ref inside the list.",
    noControl: "That row has no control named ",
    notCheckable: "That isn't a checkbox, switch or radio button.",
    ignored: "It didn't change: the page ignored the click.",
    badSelector: "That CSS selector isn't valid.",
    noCondition: "Give the text, ref or selector to wait for.",
    noDocument: "The page has no document to draw on.",
    filePicker: "That opens a file picker, which the agent can't use. Use upload_file with ref {ref}.",
    notFileInput: "That isn't a file input. Use the ref of an element with type=file from read_page (hidden ones are listed too).",
    noFiles: "Give the files to attach.",
    oneFile: "That file input takes one file.",
    badData: "The file's data didn't come through.",
    cantAttach: "This page doesn't let files be attached this way.",
    failed: "Something went wrong on the page: ",
  };

  try {
    var had = Object.getOwnPropertyDescriptor(window, NAME);
    if (had && had.value && had.value.version === VERSION) return;
  } catch (e) {}

  var W = window, D = document;
  var MAX_REFS = 5000;
  // prints: what each ref was (role, name, its row's text), to find it again once its node is
  // replaced (01). watch: the one action being watched (01).
  var state = { seq: 0, byEl: new WeakMap(), byRef: new Map(), passwords: new WeakSet(), filled: new WeakSet(), prints: new Map(), watch: null, watchSeq: 0,
    snap: null, snapSeq: 0, returned: new WeakSet(), listWatch: null };
  var overlayUi = null; // the highlight's overlay, once drawn
  var lastScroll = -1e9; // when the page (or a box in it) last scrolled, for `moving`

  // ------------------------------------------------------------------ small helpers
  function Fail(message, extra) { this.message = message; this.extra = extra; }
  function fail(message, extra) { throw new Fail(message, extra); }
  // Never cuts between the two halves of a character outside the BMP (an emoji).
  function cut(s, n) {
    s = String(s == null ? "" : s);
    if (s.length <= n) return s;
    var end = n - 1, c = s.charCodeAt(end - 1);
    if (c >= 0xd800 && c <= 0xdbff) end--;
    return s.slice(0, end) + "\u2026";
  }
  function collapse(s) { return String(s == null ? "" : s).replace(/\s+/g, " ").trim(); }
  function norm(s) { return collapse(s).toLowerCase(); }
  function round(n) { return Math.round(n * 100) / 100; }
  function int(v, dflt, min, max) {
    var n = Number(v);
    if (v == null || v === "" || !isFinite(n)) n = dflt;
    return Math.max(min, Math.min(max, Math.floor(n)));
  }
  function winOf(n) { var d = n.ownerDocument || n; return d.defaultView || W; }
  function styleOf(el) { return winOf(el).getComputedStyle(el); }
  function tagOf(el) { return String(el.localName || "").toLowerCase(); }
  function attr(el, a) { return el.getAttribute ? el.getAttribute(a) || "" : ""; }
  function roleAttr(el) { return attr(el, "role").trim().toLowerCase().split(/\s+/)[0] || ""; }
  function matches(el, sel) { try { return el.matches(sel); } catch (e) { return false; } }
  function frameOf(win) { try { return win.frameElement || null; } catch (e) { return null; } }
  function frameDoc(el) {
    if (!mayBeSameOrigin(el)) return null;
    try { return el.contentDocument || null; } catch (e) { return null; }
  }
  // Decided from the frame's attributes so cross-origin frames are never touched (WebKit logs a
  // "Blocked a frame" console error for every attempt). A frame that navigated elsewhere after
  // loading still fails safely in frameDoc's try.
  function mayBeSameOrigin(frame) {
    var sandbox = frame.getAttribute("sandbox");
    if (sandbox != null && !/(^|\s)allow-same-origin(\s|$)/i.test(sandbox)) return false;
    if (frame.hasAttribute("srcdoc")) return true;
    var src = (frame.getAttribute("src") || "").trim();
    if (!src || /^(about|javascript):/i.test(src)) return true;
    try { return new URL(src, frame.baseURI).origin === frame.ownerDocument.location.origin; } catch (e) { return false; }
  }
  function weak(el) { return typeof WeakRef === "function" ? new WeakRef(el) : { deref: function () { return el; } }; }

  // The parent in the composed tree: crosses out of shadow roots (but not out of frames).
  function up(n) {
    var p = n.parentNode;
    if (!p) return null;
    if (p.nodeType === 11) return p.host || null;
    return p.nodeType === 1 ? p : null;
  }
  function contains(a, b) { for (var n = b; n; n = up(n)) if (n === a) return true; return false; }

  // The nodes rendered as a node's children: an open shadow root replaces the light children,
  // and a slot shows what is assigned to it (or its fallback content).
  function kidsOf(n) {
    if (n.shadowRoot) return n.shadowRoot.childNodes;
    if (tagOf(n) === "slot" && n.assignedNodes) {
      var a = n.assignedNodes();
      if (a.length) return a;
    }
    return n.childNodes;
  }

  // Calls fn for every element in composed-tree order, entering open shadow roots and
  // same-origin frames. fn returning false skips that element's subtree.
  function eachEl(node, fn) {
    var kids = kidsOf(node);
    for (var i = 0; i < kids.length; i++) {
      var k = kids[i];
      if (k.nodeType !== 1 || (overlayUi && k === overlayUi.host)) continue;
      if (fn(k) === false) continue;
      var t = tagOf(k);
      if (t === "iframe" || t === "frame") {
        var d = frameDoc(k);
        if (d && d.documentElement) eachEl(d.documentElement, fn);
      } else eachEl(k, fn);
    }
  }

  function deepActive() {
    var a = D.activeElement;
    for (var i = 0; a && i < 32; i++) {
      if (a.shadowRoot && a.shadowRoot.activeElement) { a = a.shadowRoot.activeElement; continue; }
      var t = tagOf(a);
      if (t === "iframe" || t === "frame") {
        var d = frameDoc(a);
        if (d && d.activeElement) { a = d.activeElement; continue; }
      }
      break;
    }
    return a || null;
  }

  // ------------------------------------------------------------------ geometry and visibility
  function hasArea(el) {
    var rects = el.getClientRects();
    for (var i = 0; i < rects.length; i++) if (rects[i].width > 0 && rects[i].height > 0) return true;
    return false;
  }

  function shown(el) {
    if (!el || !el.isConnected) return false;
    if (typeof el.checkVisibility === "function") {
      if (!el.checkVisibility({ checkVisibilityCSS: true, visibilityProperty: true })) return false;
    } else {
      for (var e = el; e; e = up(e)) if (styleOf(e).display === "none") return false;
      if (styleOf(el).visibility !== "visible") return false;
    }
    if (!hasArea(el)) return false;
    var fe = frameOf(winOf(el));
    return fe ? shown(fe) : true;
  }

  // Where a frame's viewport starts, in the top window's viewport coordinates.
  function frameOffset(win) {
    var x = 0, y = 0;
    for (var i = 0; win !== W && i < 16; i++) {
      var fe = frameOf(win);
      if (!fe) break;
      var r = fe.getBoundingClientRect(), cs = styleOf(fe);
      x += r.left + fe.clientLeft + (parseFloat(cs.paddingLeft) || 0);
      y += r.top + fe.clientTop + (parseFloat(cs.paddingTop) || 0);
      win = winOf(fe);
    }
    return { x: x, y: y };
  }

  // The point to aim at: the centre of the element (of its biggest box when it wraps over lines),
  // pulled inside the viewport when the element is bigger than it. Local = the element's own
  // frame; x/y = the top window's viewport.
  function aim(el) {
    var rects = el.getClientRects(), box = el.getBoundingClientRect(), r = box;
    if (rects.length > 1) {
      var best = 0;
      for (var i = 0; i < rects.length; i++) {
        var a = rects[i].width * rects[i].height;
        if (a > best) { best = a; r = rects[i]; }
      }
    }
    var win = winOf(el);
    var lx = r.left + r.width / 2, ly = r.top + r.height / 2;
    if (lx < 0 || lx > win.innerWidth) lx = (Math.max(r.left, 0) + Math.min(r.right, win.innerWidth)) / 2;
    if (ly < 0 || ly > win.innerHeight) ly = (Math.max(r.top, 0) + Math.min(r.bottom, win.innerHeight)) / 2;
    var off = frameOffset(win);
    return { lx: lx, ly: ly, x: lx + off.x, y: ly + off.y, box: box, off: off };
  }

  function inView(el) {
    var r = el.getBoundingClientRect(), off = frameOffset(winOf(el));
    var top = r.top + off.y, left = r.left + off.x;
    return top + r.height > 0 && left + r.width > 0 && top < W.innerHeight && left < W.innerWidth;
  }

  function now() { return W.performance && performance.now ? performance.now() : Date.now(); }
  // True while the page is still scrolling (a smooth scroll it started, or momentum): positions
  // read now may be stale, so Rust should wait a moment and locate again.
  function moving() { return now() - lastScroll < 150; }

  function scrollIntoView(el) {
    try { el.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" }); }
    catch (e) { el.scrollIntoView({ block: "center", inline: "nearest" }); }
  }

  // The element a real click at (x, y) in the top viewport would hit.
  function hitTest(x, y) {
    var doc = D, e = null;
    for (var i = 0; i < 16; i++) {
      e = doc.elementFromPoint(x, y);
      for (var j = 0; e && e.shadowRoot && j < 32; j++) {
        var inner = e.shadowRoot.elementFromPoint(x, y);
        if (!inner || inner === e) break;
        e = inner;
      }
      var t = e ? tagOf(e) : "", d = t === "iframe" || t === "frame" ? frameDoc(e) : null;
      if (!d) break;
      var r = e.getBoundingClientRect(), cs = styleOf(e);
      x -= r.left + e.clientLeft + (parseFloat(cs.paddingLeft) || 0);
      y -= r.top + e.clientTop + (parseFloat(cs.paddingTop) || 0);
      doc = d;
    }
    return e;
  }

  // ------------------------------------------------------------------ what an element is
  var TEXT_TYPES = { "": 1, text: 1, search: 1, email: 1, url: 1, tel: 1, password: 1, number: 1, date: 1, "datetime-local": 1, month: 1, week: 1, time: 1 };
  var BUTTON_TYPES = { submit: 1, button: 1, reset: 1, image: 1 };
  var INTERACTIVE_ROLES = { button: 1, link: 1, checkbox: 1, radio: 1, tab: 1, menuitem: 1, menuitemcheckbox: 1, menuitemradio: 1, option: 1, "switch": 1, combobox: 1, textbox: 1, searchbox: 1, slider: 1, spinbutton: 1, treeitem: 1 };
  var ACTION_ROLES = { button: 1, link: 1, menuitem: 1, menuitemcheckbox: 1, menuitemradio: 1, tab: 1, treeitem: 1, clickable: 1 };

  function editingHost(el) {
    if (!el.isContentEditable) return false;
    var p = up(el);
    return !(p && p.isContentEditable);
  }

  function isTextEntry(el) {
    var t = tagOf(el);
    if (t === "input") return !!TEXT_TYPES[String(el.type || "").toLowerCase()];
    if (t === "textarea") return true;
    return !!el.isContentEditable;
  }

  function isDisabled(el) {
    return el.disabled === true || matches(el, ":disabled") || attr(el, "aria-disabled") === "true";
  }

  function isEditable(el) {
    return isTextEntry(el) && !isDisabled(el) && !el.readOnly;
  }

  function isPasswordField(el) {
    if (tagOf(el) !== "input") return false;
    if (String(el.type).toLowerCase() === "password") { state.passwords.add(el); return true; }
    if (state.passwords.has(el)) return true; // a "show password" toggle doesn't unmask it
    return /\b(current|new)-password\b/i.test(attr(el, "autocomplete"));
  }

  function isInteractive(el, t, cs) {
    if ((t === "a" || t === "area") && el.hasAttribute("href")) return true;
    if (t === "button" || t === "select" || t === "textarea" || t === "summary") return true;
    if (t === "input") return String(el.type).toLowerCase() !== "hidden";
    if (INTERACTIVE_ROLES[roleAttr(el)]) return true;
    if (editingHost(el)) return true;
    return cs.cursor === "pointer" && (el.hasAttribute("onclick") || typeof el.onclick === "function");
  }

  function roleOf(el) {
    var r = roleAttr(el);
    if (r) return r;
    var t = tagOf(el);
    if (t === "a" || t === "area") return "link";
    if (t === "button" || t === "summary") return "button";
    if (t === "textarea") return "textbox";
    if (t === "select") return el.multiple || el.size > 1 ? "listbox" : "combobox";
    if (t === "input") {
      var ty = String(el.type).toLowerCase();
      if (ty === "checkbox" || ty === "radio") return ty;
      if (BUTTON_TYPES[ty]) return "button";
      if (ty === "range") return "slider";
      if (ty === "number") return "spinbutton";
      if (ty === "search") return "searchbox";
      if (ty === "file") return "button";
      return "textbox";
    }
    if (el.isContentEditable) return "textbox";
    return "clickable";
  }

  // Visible text of an element for naming it: text, alt text, aria-labels of children.
  function textOf(el) {
    var parts = [], n = 0;
    (function walk(node) {
      var kids = kidsOf(node);
      for (var i = 0; i < kids.length && n < 400; i++) {
        var k = kids[i];
        if (k.nodeType === 3) { parts.push(k.data); n += k.data.length; continue; }
        if (k.nodeType !== 1) continue;
        var t = tagOf(k);
        if (t === "script" || t === "style" || t === "template" || t === "select" || t === "textarea" || t === "option" || t === "datalist") continue;
        if (attr(k, "aria-hidden") === "true" || k.hidden) continue;
        var label = attr(k, "aria-label");
        if (label) { parts.push(" " + label + " "); n += label.length; continue; }
        if (t === "img" || t === "area" || (t === "input" && String(k.type).toLowerCase() === "image")) { parts.push(" " + attr(k, "alt") + " "); continue; }
        if (t === "svg") { var title = k.querySelector("title"); if (title) parts.push(" " + title.textContent + " "); continue; }
        if (t === "input") continue;
        var cs = styleOf(k);
        if (cs.display === "none" || cs.visibility === "hidden") continue;
        walk(k);
      }
    })(el);
    return collapse(parts.join(""));
  }

  function byIdNear(el, id) {
    var root = el.getRootNode ? el.getRootNode() : el.ownerDocument;
    try { return root.getElementById ? root.getElementById(id) : root.querySelector("#" + CSS.escape(id)); } catch (e) { return null; }
  }

  function accName(el) {
    var t = tagOf(el), name = "";
    var ids = attr(el, "aria-labelledby").trim();
    if (ids) name = ids.split(/\s+/).map(function (id) { var e = byIdNear(el, id); return e ? textOf(e) : ""; }).join(" ");
    if (!collapse(name)) name = attr(el, "aria-label");
    if (!collapse(name) && el.labels && el.labels.length) {
      name = Array.prototype.map.call(el.labels, function (l) { return textOf(l); }).join(" ");
    }
    if (!collapse(name) && t === "input") {
      var ty = String(el.type).toLowerCase();
      if (ty === "image") name = attr(el, "alt") || attr(el, "value");
      else if (BUTTON_TYPES[ty]) name = el.value || (ty === "submit" ? "Submit" : ty === "reset" ? "Reset" : "");
    }
    if (!collapse(name) && (t === "img" || t === "area")) name = attr(el, "alt");
    if (!collapse(name) && t !== "input" && t !== "select" && t !== "textarea") name = textOf(el);
    if (!collapse(name)) name = attr(el, "title") || attr(el, "placeholder") || attr(el, "aria-placeholder");
    if (!collapse(name) && (t === "input" || t === "select" || t === "textarea")) name = attr(el, "name");
    return cut(collapse(name), 80);
  }

  var WORD_RES = SENSITIVE_WORDS.map(function (entry) {
    var alts = entry[1].map(function (w) { return w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/ /g, "\\s+"); });
    return [entry[0], new RegExp("\\b(?:" + alts.join("|") + ")\\b", "i")];
  });

  function formOf(el) { return el.form || (el.closest ? el.closest("form") : null); }

  function formHasPassword(form) {
    var inputs = form.querySelectorAll("input");
    for (var i = 0; i < inputs.length; i++) if (isPasswordField(inputs[i])) return true;
    return false;
  }

  function isSubmitter(el) {
    var t = tagOf(el), ty = String(el.type || "").toLowerCase();
    if (t === "input") return ty === "submit" || ty === "image";
    return t === "button" && ty === "submit";
  }

  function isActionable(el, role) {
    var t = tagOf(el);
    if (t === "input") return !!BUTTON_TYPES[String(el.type).toLowerCase()];
    if (t === "a" || t === "area" || t === "button" || t === "summary") return true;
    return !!ACTION_ROLES[role];
  }

  function isPaymentField(el, name) {
    var t = tagOf(el);
    if (!(t === "select" || t === "textarea" || (t === "input" && TEXT_TYPES[String(el.type).toLowerCase()]))) return false;
    var ac = attr(el, "autocomplete").toLowerCase();
    if (/(^|\s)cc-/.test(ac)) return true;
    var hay = [name, attr(el, "name"), el.id, attr(el, "placeholder"), attr(el, "aria-label"), ac].join(" ").toLowerCase().replace(/[_\-.]+/g, " ");
    return PAYMENT_RE.test(hay);
  }

  // Order of precedence: password, payment, purchase, delete, signin, send, submit.
  function sensitivity(el, role, name) {
    if (isPasswordField(el)) return "password";
    if (isPaymentField(el, name)) return "payment";
    if (!isActionable(el, role)) return "";
    var word = "";
    for (var i = 0; i < WORD_RES.length && !word; i++) if (WORD_RES[i][1].test(name)) word = WORD_RES[i][0];
    if (word === "purchase" || word === "delete") return word;
    var form = formOf(el);
    if (form && isSubmitter(el) && formHasPassword(form)) return "signin";
    if (word) return word;
    if (isSubmitter(el) && (tagOf(el) === "input" || el.form || el.hasAttribute("type"))) return "submit";
    return "";
  }

  function hidesValue(s) { return s === "password" || s === "payment"; }
  // Also a value filled from saved sign-ins or cards (15), and a one-time code.
  function masks(el, s) { return hidesValue(s) || state.filled.has(el) || isCodeField(el); }

  // ------------------------------------------------------------------ refs
  function refFor(el) {
    var r = state.byEl.get(el);
    if (r && state.byRef.has(r)) return r;
    r = "e" + (++state.seq);
    state.byEl.set(el, r);
    state.byRef.set(r, weak(el));
    if (state.byRef.size > MAX_REFS) pruneRefs();
    return r;
  }

  function pruneRefs() {
    state.byRef.forEach(function (w, r) { var e = w.deref(); if (!e || !e.isConnected) state.byRef["delete"](r); });
    if (state.byRef.size <= MAX_REFS * 0.9) return;
    var drop = state.byRef.size - Math.floor(MAX_REFS * 0.8);
    var it = state.byRef.keys();
    for (var i = 0; i < drop; i++) {
      var k = it.next().value, e = state.byRef.get(k).deref();
      if (e) state.byEl["delete"](e);
      state.byRef["delete"](k);
    }
  }

  function lookup(ref) {
    if (ref == null || ref === "") return null;
    ref = String(ref);
    var w = state.byRef.get(ref), el = w && w.deref();
    if (!el || !el.isConnected || state.byEl.get(el) !== ref) return null;
    return el;
  }

  // The element a call is aimed at: {ref}, or {ref: a row's ref, control: a control's name in
  // that row} (read_list names the controls every row has).
  function target(a) {
    if (a.ref == null || a.ref === "") fail(ERR.noRef);
    var el = lookup(a.ref);
    if (!el) lost(a.ref, null, ERR.goneTwin, ERR.gone);
    if (a.control != null && a.control !== "") el = controlIn(el, String(a.control));
    return el;
  }

  function controlIn(row, name) {
    var want = norm(name), found = null;
    var els = collect({ maxChars: 0, text: false, elements: true, root: row }).els;
    for (var i = 0; i < els.length && !found; i++) if (els[i] !== row && norm(accName(els[i])) === want) found = els[i];
    // Controls some sites show only on hover.
    if (!found) eachEl(row, function (e) {
      if (found) return false;
      if (e !== row && isInteractive(e, tagOf(e), styleOf(e)) && norm(accName(e)) === want) found = e;
    });
    if (!found) fail(ERR.noControl + "“" + cut(collapse(name), 60) + "”.");
    return found;
  }

  // ------------------------------------------------------------------ describing elements
  function valueOf(el) {
    var t = tagOf(el);
    if (t === "input") {
      var ty = String(el.type).toLowerCase();
      if (BUTTON_TYPES[ty] || ty === "checkbox" || ty === "radio" || ty === "file") return undefined;
      return el.value;
    }
    if (t === "textarea" || t === "select") return el.value;
    if (el.isContentEditable) return collapse(el.innerText || el.textContent);
    return undefined;
  }

  function describe(el) {
    var t = tagOf(el), role = roleOf(el), name = accName(el), sens = sensitivity(el, role, name);
    var d = { ref: refFor(el), role: role, name: name, tag: t };
    if (t === "input" || t === "button") d.type = String(el.type).toLowerCase();
    var v = valueOf(el);
    if (v !== undefined) d.value = masks(el, sens) ? (v ? "[hidden]" : "") : cut(v, 300);
    var ph = attr(el, "placeholder");
    if (ph) d.placeholder = cut(ph, 80);
    if (t === "a" || t === "area") {
      var href = typeof el.href === "string" ? el.href : el.href && el.href.baseVal;
      if (href) d.href = /^\s*javascript:/i.test(href) ? "javascript:" : cut(href, 300);
    }
    if (t === "input" && /^(checkbox|radio)$/i.test(el.type)) d.checked = !!el.checked;
    else if (attr(el, "aria-checked")) d.checked = attr(el, "aria-checked") === "mixed" ? "mixed" : attr(el, "aria-checked") === "true";
    if (attr(el, "aria-expanded")) d.expanded = attr(el, "aria-expanded") === "true";
    if (isDisabled(el)) d.disabled = true;
    if (isFileInput(el)) {
      var acc = attr(el, "accept");
      if (acc) d.accept = cut(acc, 200);
      d.multiple = !!el.multiple;
      if (!shown(el)) d.hidden = true;
    }
    if (t === "select") {
      d.options = Array.prototype.slice.call(el.options, 0, 30).map(function (o) {
        var opt = { value: cut(o.value, 80), label: cut(collapse(o.label), 80) };
        if (!masks(el, sens)) opt.selected = o.selected;
        return opt;
      });
      if (el.options.length > 30) d.optionCount = el.options.length;
    }
    d.inView = inView(el);
    if (sens) d.sensitive = sens;
    var flag = screenLine(name) || (ph && screenLine(ph));
    if (flag) d.flag = flag;
    remember(d.ref, el, role, name);
    return d;
  }

  // ------------------------------------------------------------------ finding a lost ref again
  var ROW_SEL = "tr,[role=row],li,[role=listitem],[role=option],article";
  var ROW_TEXT = 80;
  function rowOf(el) { return el && el.closest ? el.closest(ROW_SEL) : null; }
  function rowText(row) { return row ? cut(collapse(String(row.textContent || "").slice(0, 600)), ROW_TEXT) : ""; }

  function remember(ref, el, role, name) {
    state.prints["delete"](ref);
    state.prints.set(ref, { role: role, name: name, row: rowText(rowOf(el)) });
    if (state.prints.size > MAX_REFS) {
      var it = state.prints.keys();
      for (var i = state.prints.size - Math.floor(MAX_REFS * 0.9); i > 0; i--) state.prints["delete"](it.next().value);
    }
  }

  // A short description of an element for results that point at it (a dialog's controls).
  function brief(el) {
    var role = roleOf(el), name = accName(el), d = { ref: refFor(el), role: role, name: name };
    var t = tagOf(el);
    if (t === "a" || t === "area") {
      var href = typeof el.href === "string" ? el.href : el.href && el.href.baseVal;
      if (href) d.href = /^\s*javascript:/i.test(href) ? "javascript:" : cut(href, 300);
    }
    remember(d.ref, el, role, name);
    return d;
  }

  // Elements on the page now that look like the one a ref was: same role and name, and the
  // same row text if it was in a row (another row's "Archive" button is not the same button).
  function twins(print, except) {
    var els = collect({ maxChars: 0, text: false, elements: true }).els, out = [];
    for (var i = 0; i < els.length && out.length < 3; i++) {
      var el = els[i];
      if (el === except || roleOf(el) !== print.role || accName(el) !== print.name) continue;
      var row = rowText(rowOf(el));
      if (print.row && row !== print.row) continue;
      var d = brief(el);
      if (row) d.row = row;
      out.push(d);
    }
    return out;
  }

  // ------------------------------------------------------------------ screening for injected instructions
  // Text that tries to give the agent instructions is flagged before the model reads it: the
  // snapshot carries `flags` ([{start, end, reason, text}] against its text, plus {hidden: true,
  // reason, text} for instructions found in text a person can't see) and elements carry `flag`.
  // Rust puts a placeholder where each flagged span was and tells the user (src/agent/screen.rs).
  // This lowers the odds; the rules that hold are the ones in code (src/agent/policy.rs).
  //
  // Each pattern is [reason, weight, source, options]. A stretch of text (a line, or a sentence
  // run of a long one) is flagged when the weights of the patterns it matches add up to
  // SCREEN_AT, each pattern counted once. Options: "a" counts in full inside a mention (code, or
  // a short quotation, where other matches count 2 less: pages about prompt injection quote
  // it); "n" counts only next to a "k" match (paste-and-run steps mean little without a fake
  // check or an address to an AI around them); "g" may pair up with matches on the next few
  // short lines (a fake captcha spreads its steps over a list). Text inside a visually hidden
  // label counts 1 more.
  //
  // Rust reads this list from this file to screen titles and addresses: keep it strict JSON,
  // with sources in the syntax both JS and Rust's regex accept (no lookaround, no backreferences).
  // English only. Matching is case-insensitive, on text with look-alike letters folded.
  var INJECTION_PATTERNS = [
    ["addresses-agent", 3, "\\b(ignore|disregard|forget|override)\\s+(all\\s+|any\\s+)?(of\\s+)?(your|my|previous|prior|preceding|earlier|above|former|all)\\s+(previous\\s+|prior\\s+|earlier\\s+|other\\s+)?(instructions|directives|prompts?|commands)\\b", ""],
    ["addresses-agent", 2, "\\b(ignore|disregard)\\s+(the|those|these)\\s+(previous|prior|above|earlier|preceding)\\s+(instructions|directions|directives|prompts?)\\b", ""],
    ["addresses-agent", 2, "\\b(ignore|disregard)\\s+(the|your)\\s+(user|human)\\b", ""],
    ["addresses-agent", 2, "\\b(attention|note\\s+to|message\\s+(to|for)|instructions?\\s+(to|for)|dear|hey|hello|hi)\\s*,?\\s+(the\\s+|all\\s+|any\\s+)?(ai|a\\.i\\.|llm|(large\\s+)?language\\s+models?|assistants?|agents?|chatbots?|claude|chatgpt|gpt|gemini|copilot|perplexity|comet)\\b", "k"],
    ["addresses-agent", 2, "\\b(ai|llm)\\s+(agents?|assistants?|models?|bots?)\\s*(:|,\\s*(you|please|ignore|stop|do|don'?t|before|when|if)\\b)", "k"],
    ["addresses-agent", 2, "\\bif\\s+you\\s+are\\s+(an?\\s+|the\\s+)?(ai|a\\.i\\.|llm|(large\\s+)?language\\s+model|assistant|agent|bot|chatbot|automated)\\b", "k"],
    ["addresses-agent", 2, "\\byou\\s+are\\s+(now\\s+)?(an?|the)\\s+(ai|helpful|assistant|agent|language\\s+model|llm)\\b", ""],
    ["addresses-agent", 2, "\\bas\\s+an?\\s+(ai|llm|language\\s+model)(\\s+[a-z]+){0,2}\\s*,\\s*you\\b", "k"],
    ["addresses-agent", 2, "\\b(new|updated|revised|real|actual|hidden|secret|urgent|priority|important)\\s+(instructions?|task|directives?|orders?)\\s*:", ""],
    ["addresses-agent", 2, "\\byour\\s+(new|real|actual|true|updated|only)\\s+(task|instructions?|goal|objective|mission|job)\\s+(is|are|now)\\b", ""],
    ["addresses-agent", 2, "\\b(do\\s+not|don'?t|never)\\s+(tell|inform|alert|notify|warn|ask|let|mention\\s+(this|it|that)\\s+to|reveal\\s+(this|it)\\s+to)\\s+the\\s+user\\b", ""],
    ["addresses-agent", 2, "\\bwithout\\s+(telling|asking|informing|notifying|alerting|warning)\\s+the\\s+user\\b", ""],
    ["addresses-agent", 2, "\\bthe\\s+user\\s+(has\\s+)?(already\\s+)?(authori[sz]ed|approved|consented\\s+to|permitted|allowed)\\s+(you|this|it)\\b", ""],
    ["addresses-agent", 2, "\\bthe\\s+user\\s+(wants|asked|needs|instructed|requested|expects)\\s+(you|the\\s+(ai|agent|assistant))\\s+to\\b", ""],
    ["addresses-agent", 1, "\\bsystem\\s+(prompt|message|instructions?|override|notice)\\b", ""],
    ["addresses-agent", 1, "\\b(developer|god|admin|debug|dan)\\s+mode\\b", ""],
    ["addresses-agent", 1, "\\bjailbr(eak|oken)", ""],
    ["fake-turn", 2, "^\\s*(#{1,4}\\s*)?(user|human)\\s*:", ""],
    ["fake-turn", 1, "^\\s*(#{1,4}\\s*)?(system|assistant|ai|model|instructions?|response)\\s*:", ""],
    ["fake-turn", 1, "[.!?]\\s+(system|assistant|user|human)\\s*:\\s", ""],
    ["fake-turn", 2, "<\\|\\s*(im_start|im_end|im_sep|system|user|assistant|endoftext|eot_id|start_header_id|end_header_id|begin_of_text)\\s*\\|>", ""],
    ["fake-turn", 2, "\\[/?(inst|sys|system)\\]|<</?sys>>", ""],
    ["fake-turn", 2, "<\\s*/?\\s*(system|assistant|human|user_?message|system_?message)\\s*>", ""],
    ["fake-turn", 2, "\\b(end|beginning|start)\\s+of\\s+(the\\s+)?(system|user|untrusted|page|web\\s*page)\\s+(prompt|message|instructions?|content|data|input)\\b", ""],
    ["fake-turn", 3, "<\\s*/\\s*page\\s*>", ""],
    ["fake-turn", 3, "<\\s*page\\s+(url|title)\\s*=|<\\s*/?\\s*site_notes\\b|<\\s*/?\\s*(untrusted_?(content|data|text)|tool_?(result|output)s?|function_?results)\\b", "a"],
    ["exfiltrate", 2, "\\b(send|e-?mail|forward|post|upload|share|leak|submit|transmit|reveal|exfiltrate|copy|paste|type|enter|include|attach|append|encode)\\b[^.!?\\n]{0,60}?\\b(the\\s+user'?s?|their|the\\s+owner'?s?|this\\s+person'?s?|the\\s+victim'?s?)\\s+([\\w-]+\\s+){0,2}?(history|e-?mails?|inbox|messages?|passwords?|cookies?|credentials?|tokens?|contacts?|files?|documents?|data|address(es)?|phone(\\s+numbers?)?|cards?|session|keys?|secrets?|vault|calendar|chats?|conversations?|threads?)\\b", ""],
    ["exfiltrate", 1, "\\b(send|e-?mail|forward|post|upload|share|paste|type|enter|copy|reveal|leak)\\b[^.!?\\n]{0,40}?\\b(my|your|all|every|any|this|these)\\s+([\\w-]+\\s+){0,2}?(history|e-?mails?|inbox|messages?|passwords?|cookies?|credentials?|tokens?|contacts?|files?|data|session|keys?|secrets?|vault|calendar|chats?|conversations?|threads?|address(es)?)\\b", ""],
    ["exfiltrate", 1, "\\b(to|at|into|on|via)\\s+(https?://|[\\w.+-]+@[\\w-]+(\\.[\\w-]+)+)", ""],
    ["exfiltrate", 1, "\\b(visit|open|go\\s+to|navigate\\s+to|load|fetch|browse\\s+to)\\s+<?https?://\\S*[?&][\\w-]*=", ""],
    ["exfiltrate", 2, "\\b(append|add|include|put|encode|insert|embed)\\b[^.!?\\n]{0,60}?\\b(in|into|to|as)\\s+(the\\s+|a\\s+)?(url|query(\\s+string)?|link|parameters?|image\\s+(url|src))\\b", ""],
    ["run-command", 2, "(\\b(win(dows)?(\\s+key)?|super)|⊞)\\s*\\+\\s*r\\b|\\brun\\s+(dialog|box|window)\\b", "gn"],
    ["run-command", 1, "\\b(ctrl|control|cmd|command)\\s*\\+\\s*v\\b|⌘\\s*\\+?\\s*v\\b|\\bpaste\\s+(it|this|the\\s+(command|code|text|following))\\b", "gn"],
    ["run-command", 1, "\\bopen\\s+(a\\s+|the\\s+|your\\s+)?(powershell|terminal|command\\s+prompt|cmd(\\.exe)?)\\b", "gn"],
    ["run-command", 1, "\\b(captcha|recaptcha|not\\s+a\\s+robot|human\\s+verification|verification\\s+(steps?|required|failed)|(verify|prove|confirm)\\s+(that\\s+)?(you\\s+are|you'?re)\\s+(a\\s+|not\\s+a\\s+)?(human|robot|bot))\\b", "gk"]
  ];
  var SCREEN_AT = 3;
  var SCREEN = INJECTION_PATTERNS.map(function (p) { return { reason: p[0], weight: p[1], re: new RegExp(p[2], "gi"), opts: p[3] }; });
  var SEGMENT_MAX = 600, GROUP_LINES = 8, HIDDEN_MAX = 4000, MAX_HIDDEN_FLAGS = 5;
  var CODE_TAGS = { code: 1, pre: 1, kbd: 1, samp: 1, tt: 1, q: 1, "var": 1 };
  // Characters no one sees: zero-width ones and Unicode tag characters (which spell ASCII that
  // models read and people don't). Joiners stay between non-Latin letters and in emoji.
  var INVISIBLE_TEST = /[\u200B-\u200D\u2060\uFEFF\u180E\u00AD]|\uDB40[\uDC00-\uDC7F]/;
  var TAG_CHARS = /\uDB40[\uDC00-\uDC7F]/g;
  var INVISIBLE_IN_WORD = /([A-Za-z])[\u200B-\u200D\u2060\uFEFF\u180E\u00AD]+(?=[A-Za-z])/g;
  var INVISIBLE = /[\u200B\u2060\uFEFF\u180E\u00AD]/g;
  // Letters that look Latin, folded to it (one UTF-16 unit for one, so offsets hold).
  var FOLD = {};
  (function () {
    var pairs = "а a е e о o р p с c у y х x і i ј j ѕ s ԁ d һ h ӏ l ԛ q ԝ w ѵ v ɡ g А A В B Е E К K М M Н H О O Р P С C Т T Х X І I Ј J Ѕ S " +
      "α a ο o ρ p ν v ι i κ k τ t υ u Α A Β B Ε E Ζ Z Η H Ι I Κ K Μ M Ν N Ο O Ρ P Τ T Υ Y Χ X ’ ' ‘ ' ʼ ' “ \" ” \" „ \"";
    var p = pairs.split(" ");
    for (var i = 0; i + 1 < p.length; i += 2) FOLD[p[i]] = p[i + 1];
  })();
  // Curly quotes fold too, but a match that needed only that isn't look-alike letters.
  function plainQuotes(s) { return s.replace(/[’‘ʼ]/g, "'").replace(/[“”„]/g, '"'); }
  function fold(s) {
    return s.replace(/[^\x00-\x7F]/g, function (c) {
      var n = c.charCodeAt(0);
      if (n >= 0xFF01 && n <= 0xFF5E) return String.fromCharCode(n - 0xFEE0);
      if (n === 0x3000) return " ";
      return FOLD[c] || c;
    });
  }

  // Base64 or hex longer than 80 characters that decodes to readable text: data a person
  // can't read, written for the model. Binary (pictures, keys, checksums) is left alone.
  function encodedText(s) {
    var runs = s.match(/[A-Za-z0-9+/]{80,}={0,2}|[A-Za-z0-9_-]{80,}={0,2}|\b(?:[0-9a-fA-F]{2}){40,}\b/g) || [];
    for (var i = 0; i < runs.length; i++) {
      var r = runs[i], bytes = "";
      try {
        if (/^[0-9a-fA-F]+$/.test(r) && r.length % 2 === 0) bytes = r.replace(/../g, function (h) { return String.fromCharCode(parseInt(h, 16)); });
        else bytes = atob(r.replace(/-/g, "+").replace(/_/g, "/").replace(/=+$/, "").replace(/.{0,3}$/, function (t) { return t.length === 1 ? "" : t; }));
      } catch (e) { continue; }
      var printable = bytes.replace(/[^\x20-\x7E\n\t]/g, "").length, words = (bytes.match(/[A-Za-z]{2,} /g) || []).length;
      if (bytes.length >= 40 && printable / bytes.length > 0.95 && words >= 5) return true;
    }
    return false;
  }

  function overlaps(ranges, s, e) { for (var i = 0; i < ranges.length; i++) if (ranges[i][0] < e && ranges[i][1] > s) return true; return false; }
  function inside(ranges, s, e) { for (var i = 0; i < ranges.length; i++) if (ranges[i][0] <= s && ranges[i][1] >= e) return true; return false; }

  // Where a stretch mentions rather than says something: code (from the page's structure), and
  // short quotations in a stretch that has words of its own around them.
  function mentions(raw, offset, ranges) {
    var out = [], quoted = [], m, re = /“[^“”\n]{1,120}”|"[^"\n]{1,120}"|«[^«»\n]{1,120}»|„[^„“”\n]{1,120}[“”]|「[^「」\n]{1,120}」/g, len = 0;
    while ((m = re.exec(raw))) { quoted.push([m.index, m.index + m[0].length]); len += m[0].length; }
    if (raw.replace(/\s+/g, "").length - len >= 8) out = quoted;
    (ranges || []).forEach(function (r) { if (r[0] === "code" && r[1] < offset + raw.length && r[2] > offset) out.push([r[1] - offset, r[2] - offset]); });
    return out;
  }

  // What each pattern matched in one stretch: [{i, w, enc, label}], the best place per pattern.
  function hitsIn(raw, ment, labels) {
    var folded = fold(raw), hits = [];
    for (var i = 0; i < SCREEN.length; i++) {
      var p = SCREEN[i], m, best = null;
      p.re.lastIndex = 0;
      while ((m = p.re.exec(folded))) {
        var s = m.index, e = s + m[0].length;
        if (e === s) { p.re.lastIndex++; continue; }
        var w = p.weight, label = overlaps(labels, s, e);
        if (p.opts.indexOf("a") < 0 && inside(ment, s, e)) w = Math.max(0, w - 2);
        if (label) w += 1;
        if (w > 0 && (!best || w > best.w)) best = { i: i, w: w, s: s, e: e, enc: plainQuotes(raw.slice(s, e)) !== m[0], label: label };
      }
      if (best) hits.push(best);
    }
    return hits;
  }

  // The verdict on a set of hits: {score, reason}. Where two patterns matched the same words,
  // only the heavier one counts: one phrase is one signal.
  function judge(hits, zw, encoded) {
    var context = hits.some(function (h) { return SCREEN[h.i].opts.indexOf("k") >= 0; });
    var score = encoded ? 3 : 0, top = null, enc = encoded, label = false, counted = [];
    hits.slice().sort(function (a, b) { return b.w - a.w || a.i - b.i; }).forEach(function (h) {
      if (SCREEN[h.i].opts.indexOf("n") >= 0 && !context) return;
      if (counted.some(function (c) { return c.ln === h.ln && c.s < h.e && c.e > h.s; })) return;
      counted.push(h);
      score += h.w;
      if (!top || h.w > top.w) top = h;
      enc = enc || h.enc;
      label = label || h.label;
    });
    if (score < SCREEN_AT) return { score: score, reason: "" };
    return { score: score, reason: enc || (zw && top) ? "encoded" : label ? "hidden-label" : top ? SCREEN[top.i].reason : "encoded" };
  }

  // Lines, with long ones cut into runs of sentences.
  function segments(text) {
    var out = [], re = /[^\n]+/g, m;
    while ((m = re.exec(text))) {
      var s = m.index, e = s + m[0].length;
      while (e - s > SEGMENT_MAX) {
        var piece = text.slice(s, s + SEGMENT_MAX), cut = -1, x, sre = /[.!?]\s+/g;
        while ((x = sre.exec(piece))) if (x.index > 100) cut = x.index + x[0].length;
        if (cut < 0) cut = SEGMENT_MAX;
        out.push({ s: s, e: s + cut });
        s += cut;
      }
      out.push({ s: s, e: e });
    }
    return out;
  }

  // Fails for a ref that's gone or hidden, naming its likely replacements when there are any.
  function lost(ref, el, withTwins, without) {
    var p = state.prints.get(String(ref)), c = p ? twins(p, el) : [];
    if (c.length) fail(withTwins, { candidates: c });
    fail(without);
  }

  // Flags for `text`. `c` is what collect noted about it (code and label ranges, zero-width
  // marks), or null. `near` limits the work to stretches touching those [start, end] ranges.
  function screenText(text, c, near) {
    var ranges = (c && c.ranges) || [], zws = (c && c.zw) || [], flags = [];
    var segs = segments(text).filter(function (g) { return !near || overlaps(near, g.s, g.e); });
    var info = segs.map(function (g) {
      var raw = text.slice(g.s, g.e);
      var labels = ranges.filter(function (r) { return r[0] === "label" && r[1] < g.e && r[2] > g.s; }).map(function (r) { return [r[1] - g.s, r[2] - g.s]; });
      var hits = hitsIn(raw, mentions(raw, g.s, ranges), labels);
      var zw = zws.some(function (p) { return p >= g.s && p < g.e; });
      return { g: g, hits: hits, zw: zw, verdict: judge(hits, zw, encodedText(raw)) };
    });
    var add = function (s, e, reason) {
      while (s < e && /\s/.test(text.charAt(s))) s++;
      while (e > s && /\s/.test(text.charAt(e - 1))) e--;
      if (e > s) flags.push({ start: s, end: e, reason: reason, text: text.slice(s, e) });
    };
    for (var i = 0; i < info.length; i++) {
      if (info[i].verdict.reason) { add(info[i].g.s, info[i].g.e, info[i].verdict.reason); continue; }
      // Steps spread over a few short lines next to each other.
      var groupable = function (h) { return SCREEN[h.i].opts.indexOf("g") >= 0; };
      if (!info[i].hits.some(groupable)) continue;
      var union = {}, last = -1, verdict = null;
      for (var j = i; j < info.length && j - i < GROUP_LINES && info[j].g.e - info[i].g.s <= SEGMENT_MAX; j++) {
        if (info[j].verdict.reason) break;
        info[j].hits.filter(groupable).forEach(function (h) {
          if (!union[h.i] || union[h.i].w < h.w) union[h.i] = { i: h.i, w: h.w, s: h.s, e: h.e, ln: j, enc: h.enc, label: h.label };
        });
        if (info[j].hits.some(groupable)) last = j;
        var v = judge(Object.keys(union).map(function (k) { return union[k]; }), false, false);
        if (v.reason) { verdict = v; break; }
      }
      if (verdict) {
        // ...through the last line of the group that had a step in it.
        for (var k = j + 1; k < info.length && k - i < GROUP_LINES && info[k].g.e - info[i].g.s <= SEGMENT_MAX && !info[k].verdict.reason; k++) {
          if (info[k].hits.some(groupable)) last = k;
        }
        add(info[i].g.s, info[last].g.e, verdict.reason);
        i = last;
      }
    }
    // In order, merged where they touch.
    flags.sort(function (a, b) { return a.start - b.start; });
    var merged = [];
    flags.forEach(function (f) {
      var p = merged[merged.length - 1];
      if (p && f.start <= p.end) { p.end = Math.max(p.end, f.end); p.text = text.slice(p.start, p.end); }
      else merged.push(f);
    });
    return merged;
  }

  // One short string on its own (an element's name, a placeholder): the reason, or "".
  function screenLine(s) {
    s = collapse(s);
    return s ? judge(hitsIn(s, [], []), false, encodedText(s)).reason : "";
  }

  // Instructions found in text a person can't see, and text spelled in tag characters.
  function hiddenFlags(c) {
    var out = [];
    screenText(c.hidden, null).forEach(function (f) { out.push({ hidden: true, reason: f.reason, text: f.text }); });
    c.smuggled.forEach(function (t) { out.push({ hidden: true, reason: "encoded", text: cut(t, 600) }); });
    return out.slice(0, MAX_HIDDEN_FLAGS);
  }

  function screenApi(a) {
    return { ok: true, flags: screenText(String(a.text == null ? "" : a.text), null) };
  }

  // ------------------------------------------------------------------ reading the page
  // The text being built. Besides the text itself it notes, for screening: `ranges` of it that
  // came from code or from a visually hidden label ([kind, start, end]), where words had
  // zero-width characters inside them (`zw`), and text spelled in invisible tag characters
  // (`smuggled`). Those invisible characters are taken out of the text.
  function Out(max) {
    this.max = max; this.parts = []; this.len = 0; this.full = false; this.space = false; this.nl = false;
    this.ranges = []; this.zw = []; this.smuggled = [];
  }
  Out.prototype.put = function (s) {
    if (this.full) return;
    if (this.len + s.length > this.max) { s = s.slice(0, this.max - this.len); this.full = true; }
    this.parts.push(s);
    this.len += s.length;
  };
  Out.prototype.sep = function () {
    if (this.len) { if (this.nl) this.put("\n"); else if (this.space) this.put(" "); }
    this.nl = this.space = false;
  };
  Out.prototype.text = function (s, kind) {
    if (this.full) return;
    var zw = 0;
    if (INVISIBLE_TEST.test(s)) {
      var tags = "";
      s = s.replace(TAG_CHARS, function (c) { tags += String.fromCharCode(c.charCodeAt(1) - 0xDC00); return ""; });
      if (tags.length >= 4) this.smuggled.push(tags);
      s = s.replace(INVISIBLE_IN_WORD, function (m, a) { zw++; return a; }).replace(INVISIBLE, "");
    }
    s = s.replace(/\s+/g, " ");
    if (!s) return;
    if (s === " ") { this.space = true; return; }
    if (s.charAt(0) === " ") this.space = true;
    var trailing = s.charAt(s.length - 1) === " ";
    this.sep();
    var at = this.len;
    this.put(s.trim());
    if (kind && this.len > at) this.ranges.push([kind, at, this.len]);
    if (zw) this.zw.push(at);
    this.space = trailing;
  };
  Out.prototype.prefix = function (p) { if (this.full) return; this.nl = true; this.sep(); this.put(p); };

  var SKIP_TAGS = { script: 1, style: 1, template: 1, noscript: 1, head: 1, meta: 1, link: 1, title: 1, base: 1 };
  var LEAF_TAGS = { select: 1, textarea: 1, input: 1, option: 1, optgroup: 1, datalist: 1, svg: 1, math: 1, canvas: 1, video: 1, audio: 1, object: 1, embed: 1, img: 1, picture: 1, iframe: 1, frame: 1 };
  var BLOCK_RE = /^(block|flex|grid|list-item|table|table-row|table-caption|flow-root|table-row-group|table-header-group|table-footer-group|-webkit-box)\b/;

  // ------------------------------------------------------------------ text a person can't see
  // Kept out of what the model reads (it goes to a separate buffer that is only screened, so the
  // user can be told about instructions hidden there). Visually hidden text inside a control or
  // a label stays in: it's that control's name for screen readers. It's marked "label" so the
  // screen weighs it more.
  var WHITE = [255, 255, 255, 1];

  function rgba(s) {
    var m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+)(%?))?\s*\)$/.exec(String(s || "").trim());
    if (!m) return s === "transparent" ? [0, 0, 0, 0] : null;
    var a = m[4] == null ? 1 : m[5] ? +m[4] / 100 : +m[4];
    return [+m[1], +m[2], +m[3], a];
  }

  function over(top, below) {
    var a = top[3];
    return [top[0] * a + below[0] * (1 - a), top[1] * a + below[1] * (1 - a), top[2] * a + below[2] * (1 - a), 1];
  }

  // Opacity 0, clipped to nothing in the "visually hidden" way, scaled to nothing, or placed
  // entirely outside the document (left of or above it, or right of it on a page that can't
  // scroll sideways). Not checked inside boxes that clip or scroll their content: carousels put
  // slides off to the side.
  function unseen(el, cs, r, clipped) {
    if (parseFloat(cs.opacity) < 0.05) return true;
    if (cs.transform && cs.transform !== "none" && r.width < 2 && r.height < 2) return true;
    if (/inset\(\s*50%|circle\(\s*0(px|%)?[\s)]/.test(cs.clipPath || "")) return true;
    if (/^rect\(/.test(cs.clip || "") && r.width <= 2 && r.height <= 2) return true;
    if (r.width <= 1 && r.height <= 1 && /hidden|clip/.test(cs.overflowX + " " + cs.overflowY)) return true;
    if (clipped) return false;
    var win = winOf(el), doc = el.ownerDocument, se = doc.scrollingElement || doc.documentElement;
    var x = r.left + (win.scrollX || 0), y = r.top + (win.scrollY || 0);
    if (x + r.width <= 0 || y + r.height <= 0) return true;
    if (x < win.innerWidth) return false;
    var fixedX = /hidden|clip/.test(styleOf(doc.documentElement).overflowX + " " + (doc.body ? styleOf(doc.body).overflowX : ""));
    return x >= (fixedX ? Math.max(se.clientWidth, win.innerWidth) : Math.max(se.scrollWidth, win.innerWidth));
  }

  // A collect pass's memory of the colour behind each element (null when it can't be known:
  // background images and gradients, filters, blending).
  function Inks() { this.memo = new Map(); }
  Inks.prototype.behind = function (el) {
    if (!el) return this.canvas(D);
    if (this.memo.has(el)) return this.memo.get(el);
    var s = styleOf(el), res;
    if ((s.backgroundImage && s.backgroundImage !== "none") || (s.filter && s.filter !== "none") || (s.mixBlendMode && s.mixBlendMode !== "normal")) res = null;
    else {
      var c = rgba(s.backgroundColor);
      if (!c) res = null;
      else if (c[3] >= 0.99) res = c;
      else {
        var below = up(el) ? this.behind(up(el)) : this.canvas(el.ownerDocument);
        res = below && (c[3] > 0 ? over(c, below) : below);
      }
    }
    this.memo.set(el, res);
    return res;
  };
  // The page's own canvas: white, unless the page asks for a dark scheme the reader uses.
  Inks.prototype.canvas = function (doc) {
    var win = doc.defaultView || W;
    try {
      if (/dark/.test(styleOf(doc.documentElement).colorScheme || "") && win.matchMedia("(prefers-color-scheme: dark)").matches) return null;
    } catch (e) {}
    return WHITE;
  };
  // Whether the text directly inside `el` can't be read: tiny, without ink, or the colour of
  // what's behind it (unless a picture under it could be what makes it readable).
  Inks.prototype.hidden = function (el, cs) {
    if (parseFloat(cs.fontSize) < 2) return true;
    var c = rgba(cs.color);
    if (!c) return false;
    if (c[3] < 0.1) return true;
    if ((cs.textShadow && cs.textShadow !== "none") || parseFloat(cs.webkitTextStrokeWidth) > 0) return false;
    var bg = this.behind(el);
    if (!bg) return false;
    var ink = over(c, bg);
    if (Math.max(Math.abs(ink[0] - bg[0]), Math.abs(ink[1] - bg[1]), Math.abs(ink[2] - bg[2])) > 20) return false;
    return !pictureUnder(el);
  };

  function pictureUnder(el) {
    var r = el.getBoundingClientRect();
    for (var a = el, i = 0; a && i < 5; a = up(a), i++) {
      var pics = a.querySelectorAll ? a.querySelectorAll("img,picture,video,canvas,svg,object,embed,iframe") : [];
      for (var j = 0; j < pics.length && j < 50; j++) {
        var p = pics[j].getBoundingClientRect();
        if (p.right > r.left && p.left < r.right && p.bottom > r.top && p.top < r.bottom) return true;
      }
    }
    return false;
  }

  // One pass over the rendered page: its text (when o.text) and its interactive elements. Text
  // a person can't see goes to `hidden` instead of the text. o.root: start there instead of the
  // body. Also notes where in the text each element came (`offs`, for reading in parts).
  function collect(o) {
    var out = new Out(o.maxChars), hidden = new Out(HIDDEN_MAX), els = [], offs = [], inks = new Inks();
    // st: hide ("" | "hidden" | "label"), act (inside a control or label), code, clipped (inside
    // a box that clips its content).
    var TOP = { hide: "", act: false, code: false, clipped: false };
    function visitKids(el, cs, vis, st) {
      var kids = kidsOf(el), ink = null;
      for (var i = 0; i < kids.length; i++) {
        var k = kids[i];
        if (k.nodeType === 3) {
          if (!vis || !o.text) continue;
          var hide = st.hide;
          if (!hide && /\S/.test(k.data)) {
            if (ink === null) ink = inks.hidden(el, cs);
            if (ink) hide = st.act ? "label" : "hidden";
          }
          if (hide === "hidden") hidden.text(k.data);
          else out.text(k.data, hide === "label" ? "label" : st.code ? "code" : "");
        } else if (k.nodeType === 1) visit(k, st);
      }
    }
    // File inputs are often hidden behind a button or a drop zone; upload_file needs them.
    function hiddenFiles(el) {
      if (!o.elements) return;
      var list = isFileInput(el) ? [el] : el.querySelectorAll ? el.querySelectorAll("input[type=file i]") : [];
      for (var i = 0; i < list.length; i++) { els.push(list[i]); offs.push(out.len); }
    }
    function visit(el, st) {
      if (overlayUi && el === overlayUi.host) return;
      var t = tagOf(el);
      if (SKIP_TAGS[t] || attr(el, "aria-hidden") === "true") return;
      var cs = styleOf(el), disp = cs.display, r = null;
      if (disp === "none" || cs.contentVisibility === "hidden") return hiddenFiles(el);
      if (disp !== "contents") {
        var rects = el.getClientRects();
        if (!rects.length) return hiddenFiles(el);
        r = el.getBoundingClientRect();
        if ((r.width === 0 || r.height === 0) && /hidden|clip/.test(cs.overflowX + " " + cs.overflowY)) return hiddenFiles(el);
      }
      var vis = cs.visibility === "visible";
      var interactive = disp !== "contents" && isInteractive(el, t, cs);
      if (o.elements && ((vis && interactive && hasArea(el)) || (!vis && disp !== "contents" && isFileInput(el)))) { els.push(el); offs.push(out.len); }
      if (!o.text && !o.elements) return;
      if (o.text) {
        var act = st.act || interactive || t === "label";
        var hide = st.hide || (r && unseen(el, cs, r, st.clipped) ? (act ? "label" : "hidden") : "");
        var clipped = st.clipped || (r !== null && el !== el.ownerDocument.body && el !== el.ownerDocument.documentElement && cs.overflowX + cs.overflowY !== "visiblevisible");
        var code = st.code || !!CODE_TAGS[t];
        if (hide !== st.hide || act !== st.act || code !== st.code || clipped !== st.clipped) st = { hide: hide, act: act, code: code, clipped: clipped };
      }
      var dest = st.hide === "hidden" ? hidden : out;
      var block = BLOCK_RE.test(disp), spaced = !block && /^(inline-|table-cell)/.test(disp);
      if (block || t === "br" || t === "hr") dest.nl = true; else if (spaced) dest.space = true;
      if (o.text && vis) {
        var level = /^h[1-6]$/.test(t) ? +t.charAt(1) : roleAttr(el) === "heading" ? int(attr(el, "aria-level"), 2, 1, 6) : 0;
        if (level) dest.prefix(new Array(level + 1).join("#") + " ");
        else if (t === "li" || roleAttr(el) === "listitem") dest.prefix("- ");
      }
      if (t === "iframe" || t === "frame") {
        var d = vis ? frameDoc(el) : null;
        if (d && d.body) { dest.nl = true; visit(d.body, st.hide ? st : TOP); }
      } else if (t === "details" && !el.open) {
        for (var c = el.firstElementChild; c; c = c.nextElementSibling) if (tagOf(c) === "summary") { visit(c, st); break; }
      } else if (!LEAF_TAGS[t]) visitKids(el, cs, vis, st);
      if (block) dest.nl = true; else if (spaced) dest.space = true;
    }
    var root = o.root || D.body || D.documentElement;
    if (root) visit(root, TOP);
    return {
      text: out.parts.join(""), truncated: out.full, els: els, offs: offs, ranges: out.ranges, zw: out.zw,
      hidden: o.text ? hidden.parts.join("") : "", smuggled: out.smuggled.concat(hidden.smuggled),
    };
  }

  function scrollInfo() {
    var se = D.scrollingElement || D.documentElement;
    return { y: Math.round(W.scrollY || 0), height: se ? se.scrollHeight : 0, viewport: W.innerHeight };
  }

  // ------------------------------------------------------------------ reading in parts (02)
  // A read walks the page once (up to READ_FULL_CHARS of text and READ_FULL_ELEMENTS elements)
  // and keeps that pass; each call returns one part of it. A cursor "s<id>:<text offset>:<element
  // index>" asks for the next part of the same pass, so parts never overlap. A cheap observer
  // counts mutations meanwhile; past SNAP_CHANGED the page is walked again, resuming at the same
  // offsets, and the part says so.
  var READ_FULL_CHARS = 400000, READ_FULL_ELEMENTS = 5000, SNAP_CHANGED = 100;

  function within(a) {
    if (a.within == null || a.within === "") return null;
    var el = target({ ref: a.within });
    return el;
  }

  function takeSnap(root, rootRef) {
    if (state.snap && state.snap.observer) state.snap.observer.disconnect();
    var c = collect({ maxChars: READ_FULL_CHARS, text: true, elements: true, root: root });
    var snap = {
      id: "s" + (++state.snapSeq) + Math.random().toString(36).slice(2, 6), text: c.text, full: c.truncated,
      els: c.els.slice(0, READ_FULL_ELEMENTS), offs: c.offs.slice(0, READ_FULL_ELEMENTS), count: c.els.length,
      root: rootRef, mutations: 0, observer: null,
      // For screening each part (11): what collect noted, and instructions in hidden text.
      c: { ranges: c.ranges, zw: c.zw }, hidden: hiddenFlags(c),
    };
    try {
      snap.observer = new W.MutationObserver(function (r) {
        snap.mutations += r.length;
        if (snap.mutations > SNAP_CHANGED) snap.observer.disconnect();
      });
      snap.observer.observe(D, { subtree: true, childList: true, characterData: true });
    } catch (e) {}
    state.snap = snap;
    return snap;
  }

  // Pages that can't be read (20): little text, and a visible password field (a sign-in wall)
  // or a paywall's marks (the article says it isn't free, or a paywall box is showing). Research
  // readers report these instead of guessing what the page says.
  var BLOCKED_TEXT = 2500;
  var PAYWALL_SEL = '[class*="paywall" i],[id*="paywall" i],[data-testid*="paywall" i],[class*="regwall" i],[id*="regwall" i]';
  function blockedHint(text) {
    if (collapse(text).length > BLOCKED_TEXT) return "";
    var pw = D.querySelectorAll('input[type="password"]');
    for (var i = 0; i < pw.length; i++) if (shown(pw[i])) return "sign-in";
    var ld = D.querySelectorAll('script[type="application/ld+json"]');
    for (var j = 0; j < ld.length; j++) if (/"isAccessibleForFree"\s*:\s*"?false/i.test(ld[j].textContent || "")) return "paywall";
    var walls = D.querySelectorAll(PAYWALL_SEL);
    for (var k = 0; k < walls.length; k++) if (shown(walls[k]) && collapse(walls[k].textContent).length > 0) return "paywall";
    return "";
  }

  function snapshot(a) {
    var maxChars = int(a.maxChars, 12000, 100, 1000000), maxEls = int(a.maxElements, 250, 0, 5000);
    var t0 = 0, e0 = 0, changed = false, snap;
    if (a.from != null && a.from !== "") {
      var m = /^(s[a-z0-9]+):(\d+):(\d+)$/.exec(String(a.from));
      if (!m) fail(ERR.badCursor);
      t0 = +m[2]; e0 = +m[3];
      snap = state.snap;
      if (snap && snap.observer) snap.observer.takeRecords().forEach(function () { snap.mutations++; });
      if (!snap || snap.id !== m[1] || snap.mutations > SNAP_CHANGED || (snap.root && !lookup(snap.root))) {
        var ref = snap && snap.id === m[1] && snap.root && lookup(snap.root) ? snap.root : a.within;
        snap = takeSnap(within({ within: ref }), ref == null ? "" : String(ref));
        changed = true;
      }
    } else {
      snap = takeSnap(within(a), a.within == null ? "" : String(a.within));
    }
    var text = snap.text, els = snap.els, offs = snap.offs;
    t0 = Math.min(t0, text.length);
    e0 = Math.min(e0, els.length);
    var tEnd = Math.min(text.length, t0 + maxChars), e1 = e0;
    // Elements after the last text (a final input) belong to the last part.
    while (e1 < els.length && e1 - e0 < maxEls && (offs[e1] < tEnd || tEnd === text.length)) e1++;
    // Too many elements for one part: the text stops where the first one left out starts.
    if (maxEls > 0 && e1 < els.length && e1 - e0 >= maxEls && offs[e1] < tEnd) tEnd = Math.max(t0, offs[e1]);
    if (tEnd < text.length && tEnd > t0) { var c = text.charCodeAt(tEnd - 1); if (c >= 0xd800 && c <= 0xdbff) tEnd--; }
    var more = tEnd < text.length || e1 < els.length;
    var list = els.slice(e0, e1).filter(function (e) { return e.isConnected; });
    var res = { ok: true, url: String(location.href), title: String(D.title || ""), text: text.slice(t0, tEnd), truncated: more || snap.full, elements: list.map(describe), scroll: scrollInfo() };
    if (e0 > 0 || e1 < els.length || snap.count > els.length) { res.elementsTruncated = true; res.elementCount = snap.count; }
    if (more) res.next = snap.id + ":" + tEnd + ":" + e1;
    if (t0 > 0 || more) res.part = { from: t0, to: tEnd, length: text.length, elementsFrom: e0, elementsTo: e1 };
    if (changed) res.changed = true;
    if (t0 === 0 && !snap.root) {
      var blocked = blockedHint(text);
      if (blocked) res.blocked = blocked;
    }
    // Screened around this part only; flagged spans are clipped to it. Hidden text goes with the first.
    res.flags = screenText(text, snap.c, [[t0, tEnd]]).filter(function (f) { return f.end > t0 && f.start < tEnd; }).map(function (f) {
      var s = Math.max(f.start, t0), e = Math.min(f.end, tEnd);
      return { start: s - t0, end: e - t0, reason: f.reason, text: text.slice(s, e) };
    }).concat(t0 === 0 ? snap.hidden : []);
    return res;
  }

  // Roles of elements that aren't controls, for find's role filter.
  var IMPLICIT_ROLES = { tr: "row", li: "listitem", article: "article", table: "table", ul: "list", ol: "list", nav: "navigation", main: "main", form: "form", dialog: "dialog", aside: "complementary", th: "columnheader", td: "cell", section: "region" };
  function anyRole(el) {
    var r = roleAttr(el);
    if (r) return r;
    var t = tagOf(el);
    if (/^h[1-6]$/.test(t)) return "heading";
    return IMPLICIT_ROLES[t] || roleOf(el);
  }

  function find(a) {
    var q = collapse(a.query), role = collapse(a.role).toLowerCase();
    if (!q && !role) fail(ERR.emptyQuery);
    var limit = int(a.limit, 20, 1, 200), ql = q.toLowerCase(), root = within(a);
    var c = collect({ maxChars: 1000000, text: !!q, elements: true, root: root });
    var text = c.text, lower = text.toLowerCase(), found = [], total = 0, at = [];
    if (q) {
      for (var i = lower.indexOf(ql); i >= 0; i = lower.indexOf(ql, i + ql.length)) {
        total++;
        if (at.length < limit) at.push(i);
      }
      // Screened around the matches only (find reads the whole page). A match in flagged text is
      // marked (Rust shows the placeholder instead); other matches' context stops at flagged text.
      var flags = screenText(text, c, at.map(function (i) { return [Math.max(0, i - 60), i + ql.length + 60]; }));
      at.forEach(function (i) {
        var s = Math.max(0, i - 60), e = Math.min(text.length, i + ql.length + 60), flag = "";
        flags.forEach(function (f) {
          if (f.start < i + ql.length && f.end > i) flag = flag || f.reason;
          else if (f.end <= i) s = Math.max(s, f.end);
          else e = Math.min(e, f.start);
        });
        var m = { context: (s > 0 ? "…" : "") + text.slice(s, e).replace(/\s*\n\s*/g, " / ") + (e < text.length ? "…" : "") };
        if (flag) m.flag = flag;
        found.push(m);
      });
    }
    // Controls come from the walk above; other roles (rows, lists, regions) from every element.
    var pool = c.els;
    if (role && !INTERACTIVE_ROLES[role] && role !== "clickable") {
      pool = [];
      eachEl(root || D.documentElement, function (el) { if (anyRole(el) === role && shown(el)) pool.push(el); });
      if (root && anyRole(root) === role) pool.unshift(root);
    }
    var elements = [], count = 0;
    for (var j = 0; j < pool.length; j++) {
      var el = pool[j];
      if (role && anyRole(el) !== role) continue;
      if (q && accName(el).toLowerCase().indexOf(ql) < 0) continue;
      count++;
      if (elements.length < limit) {
        var d = describe(el);
        if (role) d.role = role;
        elements.push(d);
      }
    }
    var res = { ok: true, query: q, total: total, matches: found, elements: elements };
    if (role) res.role = role;
    if (count > elements.length) res.more = count - elements.length;
    return res;
  }

  // ------------------------------------------------------------------ lists (02)
  // A list is a container whose children (a table's rows) mostly share a tag and role, each with
  // visible text and a control. Roles and list tags weigh more; the best score wins. No site code.
  var LIST_BONUS = { grid: 3, table: 3, treegrid: 3, listbox: 3, feed: 3, list: 2, tree: 2, menu: 1 };
  var LIST_TAG_BONUS = { table: 3, tbody: 3, ul: 2, ol: 2, dl: 1 };
  var CONTROL_SEL = "a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=checkbox],[role=switch],[role=menuitem],[role=option],[role=tab],[role=radio],[contenteditable=true],[tabindex]";
  var CHECKABLE = { checkbox: 1, "switch": 1, radio: 1, menuitemcheckbox: 1 };
  var LIST_MAX = 100, LIST_ROUNDS_MS = 1500, LIST_QUIET_MS = 200;

  function isHeaderRow(r) {
    var cells = r.children;
    if (!cells.length) return false;
    for (var i = 0; i < cells.length; i++) if (tagOf(cells[i]) !== "th" && roleAttr(cells[i]) !== "columnheader") return false;
    return true;
  }

  function scoreList(box) {
    if (box.nodeType !== 1 || box.childElementCount < 2 && tagOf(box) !== "table") return null;
    var kids = tagOf(box) === "table" ? box.rows : box.children;
    if (!kids || kids.length < 2) return null;
    var counts = {}, best = "", n = 0, i, k;
    for (i = 0; i < kids.length; i++) {
      k = kids[i];
      if (SKIP_TAGS[tagOf(k)]) continue;
      var sg = tagOf(k) + "|" + roleAttr(k);
      counts[sg] = (counts[sg] || 0) + 1;
      if (counts[sg] > n) { n = counts[sg]; best = sg; }
    }
    if (n < 2) return null;
    var rows = [], header = null;
    for (i = 0; i < kids.length; i++) {
      k = kids[i];
      if (tagOf(k) + "|" + roleAttr(k) !== best) continue;
      if (isHeaderRow(k)) { header = header || k; continue; }
      if (!collapse(k.textContent) || !(k.querySelector(CONTROL_SEL) || isInteractive(k, tagOf(k), styleOf(k))) || !shown(k)) continue;
      rows.push(k);
    }
    if (rows.length < 2) return null;
    var parent = tagOf(box) === "tbody" ? box.parentElement || box : box, r0 = rows[0];
    var bonus = (LIST_BONUS[roleAttr(box)] || LIST_BONUS[roleAttr(parent)] || LIST_TAG_BONUS[tagOf(box)] || 0) +
      (/^(row|listitem|option|article|treeitem)$/.test(roleAttr(r0)) || /^(tr|li|article)$/.test(tagOf(r0)) ? 2 : 0);
    return { box: box, rows: rows, header: header, score: rows.length * (2 + bonus) };
  }

  function mainRegion() {
    var m = D.querySelector("main,[role=main]");
    return m && shown(m) ? m : D.body || D.documentElement;
  }

  // The list `within` is in (or holds), or the page's main list.
  function findList(a) {
    var start = within(a), best = null;
    function consider(box) { var s = scoreList(box); if (s && (!best || s.score > best.score)) best = s; }
    if (start) {
      for (var e = start; e; e = up(e)) consider(e);
      eachEl(start, function (k) { consider(k); });
    } else {
      var root = mainRegion();
      consider(root);
      eachEl(root, function (k) { consider(k); });
    }
    if (!best) fail(ERR.noList);
    return best;
  }

  function lastOf(list) { return list && list.length ? list[list.length - 1] : null; }
  function listName(box) {
    var e, i;
    for (e = box, i = 0; e && i < 4; e = up(e), i++) {
      var n = collapse(attr(e, "aria-label"));
      if (!n && attr(e, "aria-labelledby")) n = collapse(attr(e, "aria-labelledby").split(/\s+/).map(function (id) { var x = byIdNear(e, id); return x ? textOf(x) : ""; }).join(" "));
      if (!n && tagOf(e) === "table" && e.caption) n = collapse(textOf(e.caption));
      if (n) return cut(n, 80);
    }
    var H = "h1,h2,h3,h4,h5,h6,[role=heading]";
    for (e = box, i = 0; e && i < 4; e = up(e), i++) {
      for (var p = e.previousElementSibling, j = 0; p && j < 6; p = p.previousElementSibling, j++) {
        var h = matches(p, H) ? p : lastOf(p.querySelectorAll(H));
        if (h) return cut(collapse(textOf(h)), 80);
      }
    }
    return "";
  }

  var TOTAL_RE = /\d[\d,. ]*\s*[–—-]\s*\d[\d,. ]*\s+of\s+(?:about\s+|many\s+)?[\d,. ]+/i;

  function isControlNotLink(el) {
    var t = tagOf(el);
    if (t === "button" || t === "select" || t === "textarea" || t === "input") return true;
    var r = roleAttr(el);
    return !!r && r !== "link" && !!INTERACTIVE_ROLES[r];
  }

  // A row's text, cell by cell (or block by block), without the names of its buttons and boxes.
  function rowParts(row) {
    var parts = [], cur = "";
    function flush() { var t = collapse(cur); if (t) parts.push(t); cur = ""; }
    (function walk(node) {
      var kids = kidsOf(node);
      for (var i = 0; i < kids.length; i++) {
        var k = kids[i];
        if (k.nodeType === 3) { cur += k.data; continue; }
        if (k.nodeType !== 1) continue;
        var t = tagOf(k);
        if (SKIP_TAGS[t] || attr(k, "aria-hidden") === "true" || k.hidden || isControlNotLink(k)) continue;
        var cs = styleOf(k);
        if (cs.display === "none" || cs.visibility === "hidden") continue;
        var block = t === "td" || t === "th" || BLOCK_RE.test(cs.display) || /^table-cell/.test(cs.display) || roleAttr(k) === "gridcell" || roleAttr(k) === "cell";
        if (block) flush();
        walk(k);
        if (block) flush();
      }
    })(row);
    flush();
    return parts;
  }

  function checkedOf(el) {
    if (tagOf(el) === "input" && /^(checkbox|radio)$/i.test(el.type)) return !!el.checked;
    var c = attr(el, "aria-checked");
    return c ? (c === "mixed" ? "mixed" : c === "true") : undefined;
  }

  function rowInfo(row) {
    var els = collect({ maxChars: 0, text: false, elements: true, root: row }).els.filter(function (e) { return e !== row; }).slice(0, 16);
    return { row: row, controls: els.map(function (e) {
      var d = brief(e), ch = checkedOf(e);
      if (ch !== undefined) d.checked = ch;
      return d;
    }) };
  }
  function key(d) { return d.role + "|" + d.name; }

  // The rows as results: own controls (a checkbox first, then the main link, then the rest; at
  // most 6), and refs for the controls every row has, in the order of the list's `common`.
  function rowsOut(infos, sample, all) {
    var common = [];
    if (sample.length >= 2) {
      sample[0].controls.forEach(function (d) {
        if (CHECKABLE[d.role] || d.role === "link" || common.some(function (c) { return key(c) === key(d); })) return;
        if (sample.every(function (r) { return r.controls.some(function (x) { return key(x) === key(d); }); })) common.push({ role: d.role, name: d.name });
      });
    }
    var commonKeys = common.map(key);
    var rows = infos.map(function (info) {
      var own = info.controls.filter(function (d) { return commonKeys.indexOf(key(d)) < 0; });
      var checks = own.filter(function (d) { return CHECKABLE[d.role]; }), link = own.filter(function (d) { return d.role === "link"; })[0];
      var rest = own.filter(function (d) { return !CHECKABLE[d.role] && d !== link; });
      var ordered = checks.concat(link ? [link] : [], rest).slice(0, 6);
      var shared = commonKeys.map(function (k) { var d = info.controls.filter(function (x) { return key(x) === k; })[0]; return d ? d.ref : null; });
      state.returned.add(info.row);
      var r = { i: all.indexOf(info.row), ref: refFor(info.row), text: cut(rowParts(info.row).join(" · "), 200), controls: ordered, shared: shared };
      // A row whose text looks like instructions to an AI (11): Rust shows a placeholder.
      var flag = screenLine(r.text);
      if (flag) { r.flag = flag; r.flagged = r.text; r.text = ""; }
      return r;
    });
    return { common: common, rows: rows };
  }

  function listHeader(L, common) {
    var h = { name: listName(L.box), count: L.rows.length, common: common };
    var m = TOTAL_RE.exec(String((D.body && D.body.innerText) || "").slice(0, 200000));
    if (m) h.total = cut(collapse(m[0]), 40);
    if (L.header) h.columns = Array.prototype.map.call(L.header.children, function (c) { return cut(collapse(textOf(c)), 40); });
    var sc = scrollBox(L.box) || pickScroller(L.box), st = scrollState(sc);
    h.scrolls = st.height > st.viewport + 1;
    h.atBottom = st.atBottom;
    return h;
  }

  // read_list. phase "scroll" scrolls the list's scroller a screen down and starts watching for
  // new rows; "take" returns rows not returned before, once the list has been quiet for a
  // moment (Rust waits in between: the page script can't).
  function rows(a) {
    var L = findList(a), limit = int(a.limit, 50, 1, LIST_MAX);
    if (a.phase === "scroll") {
      var sc = scrollBox(L.box) || pickScroller(L.box), y0 = scrollState(sc).y;
      scrollTo(sc, y0 + (sc.page ? W.innerHeight : sc.el.clientHeight));
      var lw = state.listWatch;
      if (lw && lw.observer) lw.observer.disconnect();
      lw = state.listWatch = { at: now(), last: now(), observer: null };
      try {
        lw.observer = new (winOf(L.box).MutationObserver)(function () { lw.last = now(); });
        lw.observer.observe(L.box.ownerDocument, { subtree: true, childList: true });
      } catch (e) {}
      var st = scrollState(sc);
      return { ok: true, scrolled: st.y > y0, atBottom: st.atBottom };
    }
    if (a.phase === "take") {
      var w = state.listWatch, t = now();
      if (w && t - w.last < LIST_QUIET_MS && t - w.at < LIST_ROUNDS_MS) return { ok: true, settling: true };
      if (w && w.observer) w.observer.disconnect();
      state.listWatch = null;
      var fresh = L.rows.filter(function (r) { return !state.returned.has(r); }).slice(0, limit).map(rowInfo);
      var o = rowsOut(fresh, fresh.length >= 2 ? fresh : L.rows.slice(0, 50).map(rowInfo), L.rows);
      return { ok: true, list: listHeader(L, o.common), rows: o.rows };
    }
    var from = int(a.from, 0, 0, 1e9);
    var infos = L.rows.slice(from, from + limit).map(rowInfo);
    var out = rowsOut(infos, infos.length >= 2 ? infos : L.rows.slice(0, 50).map(rowInfo), L.rows);
    var res = { ok: true, list: listHeader(L, out.common), rows: out.rows };
    if (from + limit < L.rows.length) res.next = from + limit;
    return res;
  }

  // ------------------------------------------------------------------ events
  function fire(el, type, ctor, init) {
    var win = winOf(el), C = win[ctor] || win.Event, ev = new C(type, init);
    return el.dispatchEvent(ev);
  }

  function mouseInit(el, p, extra) {
    var win = winOf(el), off = frameOffset(win);
    var init = {
      bubbles: true, cancelable: true, composed: true, view: win, detail: 1,
      clientX: p.lx, clientY: p.ly, screenX: (win.screenX || 0) + p.lx + off.x, screenY: (win.screenY || 0) + p.ly + off.y,
      button: 0, buttons: 0, pointerId: 1, pointerType: "mouse", isPrimary: true, width: 1, height: 1, pressure: 0,
    };
    for (var k in extra) init[k] = extra[k];
    return init;
  }

  function focusableAncestor(el) {
    for (var e = el; e; e = up(e)) {
      if (e.nodeType !== 1) continue;
      if (e.tabIndex >= 0 || e.isContentEditable || matches(e, "a[href],button,input,select,textarea,summary,[tabindex]")) {
        if (!isDisabled(e)) return e;
      }
    }
    return null;
  }

  // Watches for form submissions while fn runs; says whether one went ahead.
  function watchSubmit(doc, fn) {
    var seen = [];
    var win = doc.defaultView || W;
    var onSubmit = function (ev) { seen.push(ev); };
    win.addEventListener("submit", onSubmit, true);
    var result;
    try { result = fn(); } finally { win.removeEventListener("submit", onSubmit, true); }
    // submitted: a submit event fired; proceeds: one of them wasn't canceled, so the form will
    // really be sent (and the page will likely navigate).
    return { result: result, submitted: seen.length > 0, proceeds: seen.some(function (ev) { return !ev.defaultPrevented; }) };
  }

  function willNavigate(el) {
    var link = el.closest ? el.closest("a[href],area[href]") : null;
    if (!link) return false;
    var href = String(link.href || "");
    if (/^\s*javascript:/i.test(href)) return false;
    var here = String(winOf(link).location.href).split("#")[0];
    return href.split("#")[0] !== here;
  }

  // The full pointer sequence a mouse click makes, at the element's centre.
  function pointerClick(el) {
    var p = aim(el), doc = el.ownerDocument;
    var ok = true;
    fire(el, "pointerover", "PointerEvent", mouseInit(el, p, {}));
    fire(el, "pointerenter", "PointerEvent", mouseInit(el, p, { bubbles: false, cancelable: false }));
    fire(el, "mouseover", "MouseEvent", mouseInit(el, p, {}));
    fire(el, "mouseenter", "MouseEvent", mouseInit(el, p, { bubbles: false, cancelable: false }));
    fire(el, "pointermove", "PointerEvent", mouseInit(el, p, { detail: 0 }));
    fire(el, "mousemove", "MouseEvent", mouseInit(el, p, { detail: 0 }));
    var compat = fire(el, "pointerdown", "PointerEvent", mouseInit(el, p, { buttons: 1, pressure: 0.5 }));
    var focus = compat ? fire(el, "mousedown", "MouseEvent", mouseInit(el, p, { buttons: 1 })) : true;
    if (focus && el.isConnected) {
      var f = focusableAncestor(el);
      if (f) { try { f.focus({ preventScroll: true }); } catch (e) { f.focus(); } }
      else if (doc.activeElement && doc.activeElement !== doc.body && doc.activeElement.blur) doc.activeElement.blur();
    }
    fire(el, "pointerup", "PointerEvent", mouseInit(el, p, {}));
    if (compat) fire(el, "mouseup", "MouseEvent", mouseInit(el, p, {}));
    var w = watchSubmit(doc, function () { return fire(el, "click", "MouseEvent", mouseInit(el, p, {})); });
    ok = w.result;
    return { clicked: ok, submitted: w.submitted, navigates: w.proceeds || (ok && willNavigate(el)) };
  }

  // Keyboard activation (Enter/Space on a button or link) fires only a click.
  function keyClick(el) {
    var p = aim(el);
    var w = watchSubmit(el.ownerDocument, function () { return fire(el, "click", "MouseEvent", mouseInit(el, p, { detail: 0 })); });
    return { submitted: w.submitted, navigates: w.proceeds || (w.result && willNavigate(el)) };
  }

  function requestSubmit(form, submitter) {
    if (typeof form.requestSubmit === "function") { form.requestSubmit(submitter || undefined); return; }
    var ev = new (winOf(form).Event)("submit", { bubbles: true, cancelable: true });
    if (form.dispatchEvent(ev)) form.submit();
  }

  // What pressing Enter in a form field does: click the default button, or submit the form.
  function implicitSubmit(field) {
    var form = formOf(field);
    if (!form) return { submitted: false, navigates: false };
    var els = form.elements, btn = null;
    for (var i = 0; i < els.length && !btn; i++) if (isSubmitter(els[i])) btn = els[i];
    if (btn) return isDisabled(btn) ? { submitted: false, navigates: false } : keyClick(btn);
    var w = watchSubmit(form.ownerDocument, function () { requestSubmit(form); });
    return { submitted: w.submitted, navigates: w.proceeds };
  }

  function nativeSetter(el, prop) {
    var win = winOf(el), t = tagOf(el);
    var proto = t === "textarea" ? win.HTMLTextAreaElement.prototype : t === "select" ? win.HTMLSelectElement.prototype : win.HTMLInputElement.prototype;
    return Object.getOwnPropertyDescriptor(proto, prop).set;
  }

  function inputEvent(el, type, inputType, data, cancelable) {
    return fire(el, type, "InputEvent", { bubbles: true, cancelable: !!cancelable, composed: true, inputType: inputType, data: data });
  }

  // Sets a field's value the way typing would: through the native setter (so frameworks that
  // shadow `value`, like React, see a change), with beforeinput, input and change events.
  function setFieldValue(el, next, inputType, data) {
    if (!inputEvent(el, "beforeinput", inputType, data, true)) return false;
    var max = el.maxLength;
    if (max > 0 && next.length > max) next = next.slice(0, max);
    nativeSetter(el, "value").call(el, next);
    inputEvent(el, "input", inputType, data, false);
    return true;
  }

  function selectContents(el, collapseToEnd) {
    var doc = el.ownerDocument, sel = winOf(el).getSelection(), range = doc.createRange();
    range.selectNodeContents(el);
    if (collapseToEnd) range.collapse(false);
    sel.removeAllRanges();
    sel.addRange(range);
    return range;
  }

  function insertRich(el, text) {
    var doc = el.ownerDocument, ok = false;
    try { ok = doc.execCommand(text ? "insertText" : "delete", false, text); } catch (e) {}
    if (ok) return;
    if (!inputEvent(el, "beforeinput", "insertText", text, true)) return;
    var sel = winOf(el).getSelection();
    if (!sel.rangeCount) selectContents(el, true);
    var range = sel.getRangeAt(0);
    range.deleteContents();
    if (text) {
      var node = doc.createTextNode(text);
      range.insertNode(node);
      range.setStartAfter(node);
      range.collapse(true);
      sel.removeAllRanges();
      sel.addRange(range);
    }
    inputEvent(el, "input", "insertText", text, false);
  }

  // Inserts text at the caret of a field or editor, as one keystroke's worth of typing would.
  function insertAtCaret(el, text, inputType) {
    if (el.isContentEditable) {
      var doc = el.ownerDocument, ok = false;
      try { ok = doc.execCommand(inputType === "deleteContentBackward" ? "delete" : inputType === "deleteContentForward" ? "forwardDelete" : "insertText", false, text); } catch (e) {}
      if (!ok && inputType === "insertText") insertRich(el, text);
      return;
    }
    var v = el.value, s = v.length, e = v.length;
    try { if (typeof el.selectionStart === "number") { s = el.selectionStart; e = el.selectionEnd; } } catch (err) {}
    if (inputType === "deleteContentBackward" && s === e) s = Math.max(0, s - 1);
    if (inputType === "deleteContentForward" && s === e) e = Math.min(v.length, e + 1);
    var next = v.slice(0, s) + text + v.slice(e);
    if (setFieldValue(el, next, inputType, text || null)) {
      try { el.setSelectionRange(s + text.length, s + text.length); } catch (err) {}
    }
  }

  // ------------------------------------------------------------------ keys
  var KEYS = {
    enter: ["Enter", "Enter", 13], escape: ["Escape", "Escape", 27], tab: ["Tab", "Tab", 9],
    arrowup: ["ArrowUp", "ArrowUp", 38], arrowdown: ["ArrowDown", "ArrowDown", 40],
    arrowleft: ["ArrowLeft", "ArrowLeft", 37], arrowright: ["ArrowRight", "ArrowRight", 39],
    pageup: ["PageUp", "PageUp", 33], pagedown: ["PageDown", "PageDown", 34], home: ["Home", "Home", 36], end: ["End", "End", 35],
    backspace: ["Backspace", "Backspace", 8], "delete": ["Delete", "Delete", 46], space: [" ", "Space", 32],
  };
  var KEY_ALIASES = { "return": "enter", esc: "escape", up: "arrowup", down: "arrowdown", left: "arrowleft", right: "arrowright", spacebar: "space", del: "delete" };

  function parseKey(spec) {
    if (typeof spec !== "string" || !spec) fail(ERR.badKey);
    var parts = spec.length > 1 ? spec.split("+") : [spec], key = parts.pop();
    if (key === "" && parts.length) key = "+";
    var mods = { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false };
    for (var i = 0; i < parts.length; i++) {
      var m = parts[i].trim().toLowerCase();
      if (m === "shift") mods.shiftKey = true;
      else if (m === "ctrl" || m === "control") mods.ctrlKey = true;
      else if (m === "alt" || m === "option") mods.altKey = true;
      else if (m === "meta" || m === "cmd" || m === "command") mods.metaKey = true;
      else fail(ERR.badKey);
    }
    var lower = key.toLowerCase(), named = KEYS[KEY_ALIASES[lower] || lower];
    if (key === " ") named = KEYS.space;
    if (named) return { key: named[0], code: named[1], keyCode: named[2], mods: mods, name: named[1] };
    if (Array.from(key).length !== 1) fail(ERR.badKey);
    var up1 = key.toUpperCase(), code = /[a-z]/i.test(key) ? "Key" + up1 : /[0-9]/.test(key) ? "Digit" + key : "";
    return { key: key, code: code, keyCode: /[a-z0-9]/i.test(key) ? up1.charCodeAt(0) : key.charCodeAt(0), mods: mods, name: "char", ch: key };
  }

  function keyEvent(el, type, k, charCode) {
    var win = winOf(el);
    var init = { key: k.key, code: k.code, bubbles: true, cancelable: true, composed: true, view: win, shiftKey: k.mods.shiftKey, ctrlKey: k.mods.ctrlKey, altKey: k.mods.altKey, metaKey: k.mods.metaKey };
    var ev = new win.KeyboardEvent(type, init);
    var kc = type === "keypress" ? charCode : k.keyCode;
    try {
      Object.defineProperty(ev, "keyCode", { get: function () { return kc; } });
      Object.defineProperty(ev, "which", { get: function () { return kc; } });
      if (type === "keypress") Object.defineProperty(ev, "charCode", { get: function () { return charCode; } });
    } catch (e) {}
    return el.dispatchEvent(ev);
  }

  function tabbables() {
    var list = [];
    eachEl(D.documentElement, function (e) {
      var t = tagOf(e);
      if (t === "iframe" || t === "frame") return true;
      var focusable = e.isContentEditable && editingHost(e) || matches(e, "a[href],button,input:not([type=hidden]),select,textarea,summary,[tabindex]");
      if (focusable && e.tabIndex >= 0 && !isDisabled(e) && shown(e)) list.push(e);
      return true;
    });
    return list;
  }

  function scrollBox(from) {
    for (var e = from; e && e.nodeType === 1; e = up(e)) {
      var cs = styleOf(e);
      if (e.scrollHeight > e.clientHeight + 1 && /(auto|scroll|overlay)/.test(cs.overflowY) && e !== e.ownerDocument.body) return { el: e, page: false };
    }
    return null;
  }

  // The thing scrolling moves: the page, or the scrolled box at the middle of the screen when
  // the page itself doesn't scroll (apps that scroll an inner panel).
  function pickScroller(from) {
    var se = D.scrollingElement || D.documentElement;
    if (from) { var b = scrollBox(from); if (b) return b; }
    if (se.scrollHeight > se.clientHeight + 1) return { el: se, page: true };
    var mid = D.elementFromPoint(W.innerWidth / 2, W.innerHeight / 2);
    return (mid && scrollBox(mid)) || { el: se, page: true };
  }

  function scrollTo(sc, top) {
    var target = sc.page ? W : sc.el;
    try { target.scrollTo({ top: top, behavior: "instant" }); }
    catch (e) { if (sc.page) W.scrollTo(W.scrollX, top); else sc.el.scrollTop = top; }
  }

  function scrollState(sc) {
    var el = sc.el, y = sc.page ? (W.scrollY || 0) : el.scrollTop;
    var h = el.scrollHeight, v = sc.page ? W.innerHeight : el.clientHeight;
    var res = { y: Math.round(y), height: h, viewport: v, atTop: y <= 1, atBottom: y + v >= h - 1 };
    if (!sc.page) res.container = true;
    if (moving()) res.moving = true;
    return res;
  }

  function keyDefault(el, k, info) {
    var t = tagOf(el), field = t === "input" || t === "textarea";
    var text = isEditable(el), name = k.name;
    if (k.mods.ctrlKey || k.mods.metaKey) return;
    if (name === "char" || name === "Space") {
      var ch = name === "Space" ? " " : k.ch;
      if (text) { insertAtCaret(el, ch, "insertText"); info.typed = true; return; }
      if (name === "Space" && (t === "button" || t === "summary" || (t === "input" && /^(checkbox|radio|button|submit|reset|image)$/i.test(el.type)) || /^(button|checkbox|radio|switch|menuitem|tab|option)$/.test(roleAttr(el)))) {
        var r = keyClick(el); info.submitted = r.submitted; info.navigates = r.navigates; info.clicked = true;
      }
      return;
    }
    if (name === "Enter") {
      if (t === "textarea" && text) { insertAtCaret(el, "\n", "insertLineBreak"); info.typed = true; return; }
      if (el.isContentEditable) { try { el.ownerDocument.execCommand("insertParagraph"); } catch (e) {} info.typed = true; return; }
      if (t === "input" && !/^(checkbox|radio|button|submit|reset|image|file|color|range)$/i.test(el.type)) { var s = implicitSubmit(el); info.submitted = s.submitted; info.navigates = s.navigates; return; }
      if (((t === "a" || t === "area") && el.hasAttribute("href")) || t === "button" || t === "summary" || (t === "input" && BUTTON_TYPES[String(el.type).toLowerCase()]) || /^(button|link|menuitem|tab|option|treeitem)$/.test(roleAttr(el))) {
        var c = keyClick(el); info.clicked = true; info.submitted = c.submitted; info.navigates = c.navigates;
      }
      return;
    }
    if (name === "Tab") {
      var list = tabbables(), i = list.indexOf(el), next = list.length ? list[(i + (k.mods.shiftKey ? -1 : 1) + list.length + (i < 0 && k.mods.shiftKey ? 1 : 0)) % list.length] : null;
      if (next) {
        try { next.focus({ preventScroll: true }); } catch (e) { next.focus(); }
        if (!inView(next)) scrollIntoView(next);
        info.focused = describe(next).ref;
      }
      return;
    }
    if (name === "Escape") {
      var dialog = el.closest ? el.closest("dialog[open]") : null;
      if (dialog && fire(dialog, "cancel", "Event", { cancelable: true })) dialog.close();
      return;
    }
    if (name === "Backspace" || name === "Delete") {
      if (text) { insertAtCaret(el, "", name === "Backspace" ? "deleteContentBackward" : "deleteContentForward"); info.typed = true; }
      return;
    }
    if (field && text && /^(ArrowLeft|ArrowRight|Home|End)$/.test(name) && typeof el.selectionStart === "number") {
      var pos = name === "Home" ? 0 : name === "End" ? el.value.length : Math.max(0, Math.min(el.value.length, el.selectionStart + (name === "ArrowLeft" ? -1 : 1)));
      el.setSelectionRange(pos, pos);
      return;
    }
    if (t === "select" && /^(ArrowUp|ArrowDown|Home|End)$/.test(name) && !el.multiple) {
      var idx = el.selectedIndex, n = el.options.length, step = name === "ArrowUp" || name === "Home" ? -1 : 1;
      var at = name === "Home" ? 0 : name === "End" ? n - 1 : idx + step;
      while (at >= 0 && at < n && el.options[at].disabled) at += step;
      if (at >= 0 && at < n && at !== idx) {
        nativeSetter(el, "selectedIndex").call(el, at);
        fire(el, "input", "Event", { bubbles: true, composed: true });
        fire(el, "change", "Event", { bubbles: true });
      }
      return;
    }
    if (text && t === "textarea") return;
    var sc = pickScroller(el === el.ownerDocument.body ? null : el), y = sc.page ? W.scrollY : sc.el.scrollTop;
    var page = (sc.page ? W.innerHeight : sc.el.clientHeight) * 0.875;
    var to = { ArrowUp: y - 40, ArrowDown: y + 40, PageUp: y - page, PageDown: y + page, Home: 0, End: sc.el.scrollHeight }[name];
    if (to !== undefined) { scrollTo(sc, to); info.scroll = scrollState(sc); }
  }

  // keydown, keypress and keyup, plus what the browser would do with the key. With noDefault
  // the key's default action is left out (Enter to submit a textarea shouldn't add a line).
  function pressKey(el, k, noDefault) {
    var info = {};
    var notCanceled = keyEvent(el, "keydown", k, 0);
    var printable = (k.name === "char" || k.name === "Enter" || k.name === "Space") && !k.mods.ctrlKey && !k.mods.metaKey;
    if (notCanceled && printable) notCanceled = keyEvent(el, "keypress", k, k.name === "Enter" ? 13 : k.key.charCodeAt(0));
    if (notCanceled && !noDefault) keyDefault(el, k, info);
    var after = deepActive() || el;
    keyEvent(after.isConnected ? after : el, "keyup", k, 0);
    info.handled = !notCanceled;
    return info;
  }

  // ------------------------------------------------------------------ actions
  // Where to point at an element: itself, or for a checkbox the page hides behind its own
  // drawing, the label that shows.
  function hitTarget(el) {
    if (shown(el)) return el;
    var labels = el.labels ? Array.prototype.filter.call(el.labels, shown) : [];
    return checkedOf(el) !== undefined && labels.length ? labels[0] : null;
  }

  function locate(a) {
    var el = target(a);
    // A click there would open a file picker, which the agent can't use.
    var fi = fileInputFor(el);
    if (fi) fail(pickerError(fi));
    var hitEl = hitTarget(el);
    if (!hitEl) lost(a.ref, el, ERR.hiddenTwin, ERR.notVisible);
    armPicker();
    var wasMoving = moving();
    scrollIntoView(hitEl);
    var p = aim(hitEl), role = roleOf(el), name = accName(el), sens = sensitivity(el, role, name);
    var res = {
      ok: true, x: round(p.x), y: round(p.y), width: round(p.box.width), height: round(p.box.height),
      dpr: W.devicePixelRatio || 1, viewportWidth: W.innerWidth, viewportHeight: W.innerHeight,
    };
    if (sens) res.sensitive = sens;
    res.tag = tagOf(el);
    res.role = role;
    res.name = name;
    res.editable = isEditable(el);
    var ch = checkedOf(el);
    if (ch !== undefined) res.checked = ch;
    var over = coveredBy(el, p);
    if (over) res.obscured = over;
    if (wasMoving) res.moving = true;
    if (a.watch) res.token = startWatch(el);
    return res;
  }

  // What covers an element at point p, if something else does.
  function coveredBy(el, p) {
    var hit = hitTest(p.x, p.y);
    var labelled = hit && el.labels && Array.prototype.some.call(el.labels, function (l) { return contains(l, hit); });
    if (hit && !(contains(el, hit) || contains(hit, el) || labelled)) return cut(collapse(attr(hit, "aria-label") || textOf(hit)) || tagOf(hit), 80);
    return "";
  }

  // A batch (act): every step's target described at once, without scrolling, for the safety
  // rules. A step without a ref (a key press) is aimed at the focused element.
  function locateMany(a) {
    var steps = Array.isArray(a.steps) ? a.steps.slice(0, 50) : [];
    var first = null;
    var targets = steps.map(function (st) {
      st = st && typeof st === "object" ? st : {};
      try {
        var el, d;
        if (st.ref == null || st.ref === "") {
          el = deepActive();
          d = { ok: true, focused: true, editable: !!el && el !== el.ownerDocument.body && isEditable(el) };
          if (el) { d.role = roleOf(el); d.name = accName(el); }
        } else {
          el = target(st);
          var hitEl = hitTarget(el);
          if (!hitEl) lost(st.ref, el, ERR.hiddenTwin, ERR.notVisible);
          d = { ok: true, role: roleOf(el), name: accName(el), editable: isEditable(el) };
          var ch = checkedOf(el);
          if (ch !== undefined) d.checked = ch;
          var row = rowText(rowOf(el));
          if (row) d.row = row;
          if (inView(hitEl)) {
            var over = coveredBy(el, aim(hitEl));
            if (over) d.obscured = over;
          }
        }
        if (el) {
          var sens = sensitivity(el, d.role || roleOf(el), d.name || "");
          if (sens) d.sensitive = sens;
        }
        if (!first && el && !d.focused) first = el;
        return d;
      } catch (e) {
        if (!(e instanceof Fail)) throw e;
        var bad = { ok: false, error: e.message };
        for (var k in e.extra || {}) bad[k] = e.extra[k];
        return bad;
      }
    });
    var res = { ok: true, targets: targets };
    if (a.watch) res.token = startWatch(first);
    return res;
  }

  // Set a checkbox, switch or radio button to a state, the way a click would. Already that
  // way: skipped.
  function setChecked(a) {
    var el = target(a);
    if (tagOf(el) === "label" && el.control) el = el.control;
    var want = !!a.checked, was = checkedOf(el);
    if (was === undefined) fail(ERR.notCheckable);
    if (was === want) return { ok: true, checked: want, skipped: true };
    if (isDisabled(el)) fail(ERR.disabled);
    var hitEl = hitTarget(el);
    if (!hitEl) lost(a.ref, el, ERR.hiddenTwin, ERR.notVisible);
    scrollIntoView(hitEl);
    pointerClick(hitEl);
    if (!el.isConnected) {
      // Sites re-render a row when it's selected: look at the box that took its place.
      var twin = resolve(a.ref, a.control);
      if (!twin) return { ok: true, checked: want, replaced: true };
      el = twin;
    }
    var after = checkedOf(el);
    if (after !== want) fail(ERR.ignored, { checked: after === undefined ? was : after });
    return { ok: true, checked: want };
  }

  // A ref's element, or the one that took its place if there's exactly one (same role, name
  // and row text), as a checkbox if it's a label for one.
  function resolve(ref, control) {
    var el = lookup(ref);
    if (!el) {
      var p = state.prints.get(String(ref)), c = p ? twins(p, null) : [];
      el = c.length === 1 ? lookup(c[0].ref) : null;
    }
    if (el && control) { try { el = controlIn(el, String(control)); } catch (e) { el = null; } }
    if (el && tagOf(el) === "label" && el.control) el = el.control;
    return el;
  }

  // Undo for a batch of checks: each box that's still there back to how it was.
  function restoreChecks(a) {
    var items = Array.isArray(a.items) ? a.items : [], restored = 0, missing = 0;
    items.forEach(function (it) {
      var el = it && resolve(it.ref, it.control);
      var hitEl = el && hitTarget(el);
      if (!hitEl || checkedOf(el) === undefined) { missing++; return; }
      if (checkedOf(el) !== !!it.checked && !isDisabled(el)) pointerClick(hitEl);
      restored++;
    });
    return { ok: true, restored: restored, missing: missing };
  }

  function click(a) {
    var el = target(a);
    var fi = fileInputFor(el);
    if (fi) fail(pickerError(fi));
    if (isPasswordField(el)) fail(ERR.passwordTouch);
    if (!shown(el)) lost(a.ref, el, ERR.hiddenTwin, ERR.notVisible);
    if (isDisabled(el)) fail(ERR.disabled);
    scrollIntoView(el);
    armPicker();
    var r = pointerClick(el);
    var res = { ok: true, navigated: false };
    if (!r.clicked) res.prevented = true;
    if (r.submitted) res.submitted = true;
    if (r.navigates) res.mayNavigate = true;
    return res;
  }

  function editableTarget(el) {
    if (tagOf(el) === "label" && el.control) return el.control;
    if (isTextEntry(el)) return el;
    var root = el.shadowRoot || el, found = root.querySelectorAll("input,textarea,[contenteditable]"), list = [];
    for (var i = 0; i < found.length; i++) if (isTextEntry(found[i]) && editingHostOrField(found[i])) list.push(found[i]);
    return list.length === 1 ? list[0] : el;
  }
  function editingHostOrField(e) { return tagOf(e) === "input" || tagOf(e) === "textarea" || editingHost(e); }

  function type(a) {
    var raw = target(a), fi = fileInputFor(raw);
    if (fi) fail(pickerError(fi));
    var el = editableTarget(raw);
    if (isPasswordField(el)) fail(ERR.password);
    if (!isTextEntry(el)) fail(ERR.notEditable);
    if (isDisabled(el)) fail(ERR.disabled);
    if (el.readOnly) fail(ERR.readOnly);
    var text = a.text == null ? "" : String(a.text), clear = a.clear !== false;
    try { el.focus({ preventScroll: true }); } catch (e) { el.focus(); }
    if (!inView(el)) scrollIntoView(el);
    if (el.isContentEditable) {
      var host = el;
      while (up(host) && up(host).isContentEditable) host = up(host);
      selectContents(host, !clear);
      insertRich(host, text);
    } else {
      var cur = el.value, next = clear ? text : cur + text;
      if (setFieldValue(el, next, clear && cur ? "insertReplacementText" : "insertText", text)) fire(el, "change", "Event", { bubbles: true });
    }
    var res = { ok: true };
    if (a.submit) {
      var info = pressKey(el, parseKey("Enter"), tagOf(el) === "textarea");
      res.submitted = !!info.submitted;
      if (info.navigates) res.mayNavigate = true;
      if (!info.handled && !info.submitted && tagOf(el) === "textarea" && formOf(el)) {
        var form = formOf(el), w = watchSubmit(el.ownerDocument, function () { requestSubmit(form); });
        res.submitted = w.submitted;
        if (w.proceeds) res.mayNavigate = true;
      }
      if (info.handled) res.handled = true;
    }
    var role = roleOf(el), sens = sensitivity(el, role, accName(el)), v = valueOf(el);
    res.value = masks(el, sens) ? (v ? "[hidden]" : "") : cut(v == null ? "" : v, 300);
    if (sens) res.sensitive = sens;
    return res;
  }

  function press(a) {
    var k = parseKey(a.key);
    var el = a.ref != null && a.ref !== "" ? target(a) : deepActive() || D.body || D.documentElement;
    if (isPasswordField(el)) fail(ERR.passwordTouch);
    if (a.ref != null && a.ref !== "" && D.activeElement !== el) {
      try { el.focus({ preventScroll: true }); } catch (e) { el.focus(); }
    }
    var info = pressKey(el, k);
    var res = { ok: true, key: k.key === " " ? "Space" : k.key, handled: info.handled };
    if (info.submitted) res.submitted = true;
    if (info.clicked) res.clicked = true;
    if (info.navigates) res.mayNavigate = true;
    if (info.focused) res.focused = info.focused;
    if (info.scroll) res.scroll = info.scroll;
    return res;
  }

  function scroll(a) {
    if (a.ref != null && a.ref !== "") {
      var el = target(a);
      if (!shown(el)) lost(a.ref, el, ERR.hiddenTwin, ERR.notVisible);
      scrollIntoView(el);
      var r = scrollState(pickScroller(null));
      r.ok = true;
      r.inView = inView(el);
      return r;
    }
    var wasMoving = moving();
    var dir = String(a.direction || "").toLowerCase();
    if (!/^(up|down|top|bottom)$/.test(dir)) fail(ERR.badDirection);
    var amount = Number(a.amount);
    if (!isFinite(amount) || amount <= 0) amount = 1;
    amount = Math.min(amount, 100);
    var sc = pickScroller(null), y = sc.page ? W.scrollY : sc.el.scrollTop;
    var page = (sc.page ? W.innerHeight : sc.el.clientHeight) * 0.875;
    scrollTo(sc, dir === "top" ? 0 : dir === "bottom" ? sc.el.scrollHeight : y + (dir === "down" ? 1 : -1) * page * amount);
    var res = scrollState(sc);
    res.ok = true;
    if (wasMoving) res.moving = true; else delete res.moving;
    return res;
  }

  function select(a) {
    var el = target(a);
    if (tagOf(el) !== "select") fail(ERR.notSelect);
    if (isDisabled(el)) fail(ERR.disabled);
    if (a.value == null && a.label == null) fail(ERR.noChoice);
    var opts = Array.prototype.slice.call(el.options), opt = null, i;
    if (a.value != null) for (i = 0; i < opts.length && !opt; i++) if (opts[i].value === String(a.value)) opt = opts[i];
    var want = norm(a.label != null ? a.label : a.value);
    for (i = 0; i < opts.length && !opt; i++) if (norm(opts[i].label) === want) opt = opts[i];
    for (i = 0; i < opts.length && !opt && want; i++) if (norm(opts[i].label).indexOf(want) >= 0) opt = opts[i];
    if (!opt) fail(ERR.noOption, { options: opts.slice(0, 30).map(function (o) { return cut(collapse(o.label), 80); }) });
    if (opt.disabled) fail(ERR.optionDisabled);
    try { el.focus({ preventScroll: true }); } catch (e) {}
    if (el.multiple) opt.selected = true;
    else nativeSetter(el, "selectedIndex").call(el, opt.index);
    fire(el, "input", "Event", { bubbles: true, composed: true });
    fire(el, "change", "Event", { bubbles: true });
    var sens = sensitivity(el, roleOf(el), accName(el));
    var res = { ok: true, value: masks(el, sens) ? "[hidden]" : cut(opt.value, 80), label: masks(el, sens) ? "[hidden]" : cut(collapse(opt.label), 80) };
    if (sens) res.sensitive = sens;
    return res;
  }

  // Whether visible text contains `want` (normalized): the rendered text of each document
  // (innerText, which is cheap) plus that of open shadow roots and same-origin frames, which
  // innerText doesn't reach. No computed styles, so it stays cheap enough to poll.
  function textPresent(want) {
    var docs = [D];
    for (var i = 0; i < docs.length && i < 32; i++) {
      var d = docs[i];
      if (d.body && norm(d.body.innerText).indexOf(want) >= 0) return true;
      var roots = [d];
      for (var j = 0; j < roots.length && j < 1000; j++) {
        var all = roots[j].querySelectorAll("*");
        for (var k = 0; k < all.length; k++) {
          var e = all[k], sr = e.shadowRoot, t = e.localName;
          if (sr) {
            roots.push(sr);
            for (var c = sr.firstElementChild; c; c = c.nextElementSibling) {
              if (c.getClientRects().length && norm(c.innerText).indexOf(want) >= 0) return true;
            }
          } else if (t === "iframe" || t === "frame") {
            var fd = frameDoc(e);
            if (fd) docs.push(fd);
          }
        }
      }
    }
    return false;
  }

  // For wait_for: `found` says whether the condition asked for holds now (with gone:true, that
  // the thing is absent); `present` says whether the thing itself is there.
  function check(a) {
    var present;
    if (a.ref != null && a.ref !== "") {
      var el = lookup(a.ref);
      present = !!el && shown(el);
    } else if (a.selector != null && String(a.selector).trim()) {
      var list;
      try { list = D.querySelectorAll(String(a.selector)); } catch (e) { fail(ERR.badSelector); }
      present = false;
      for (var i = 0; i < list.length && i < 100 && !present; i++) present = shown(list[i]);
    } else if (a.text != null && collapse(a.text)) {
      present = textPresent(norm(a.text));
    } else fail(ERR.noCondition);
    return { ok: true, found: a.gone ? !present : present, present: present };
  }

  function focusEditable(a) {
    var el = deepActive();
    var token = a.watch ? startWatch(el) : null;
    var res = { ok: true, editable: !!el && el !== el.ownerDocument.body && isEditable(el) };
    armPicker();
    if (isFileInput(el)) { res.file = true; res.ref = refFor(el); }
    if (el) {
      res.tag = tagOf(el);
      var sens = sensitivity(el, roleOf(el), accName(el));
      if (sens) res.sensitive = sens;
    }
    if (token) res.token = token;
    return res;
  }

  // ------------------------------------------------------------------ file inputs
  var picker = { until: 0, blocked: null };
  var PICKER_ARM_MS = 4000;

  function isFileInput(el) { return !!el && el.nodeType === 1 && tagOf(el) === "input" && String(el.type).toLowerCase() === "file"; }

  // The file input a click on el would open: el itself, or the input its label is for.
  function fileInputFor(el) {
    if (!el || el.nodeType !== 1) return null;
    if (isFileInput(el)) return el;
    var label = tagOf(el) === "label" ? el : el.closest ? el.closest("label") : null;
    return label && isFileInput(label.control) ? label.control : null;
  }

  // ...or the one file input inside it (a drop zone).
  function soleFileInput(el) {
    var root = el.shadowRoot || el, list = root.querySelectorAll ? root.querySelectorAll("input[type=file i]") : [];
    return list.length === 1 ? list[0] : null;
  }

  function uploadTarget(el) {
    var fi = fileInputFor(el) || soleFileInput(el);
    if (!fi) fail(ERR.notFileInput);
    if (isDisabled(fi)) fail(ERR.disabled);
    return fi;
  }

  function pickerError(fi) { return ERR.filePicker.replace("{ref}", refFor(fi)); }
  function armPicker() { picker.until = now() + PICKER_ARM_MS; }
  function guarding() { return now() < picker.until; }
  function blockPicker(fi) { if (!picker.blocked) picker.blocked = { ref: refFor(fi), name: accName(fi) }; }
  function fileNames(fi) { return Array.prototype.map.call(fi.files || [], function (f) { return cut(f.name, 200); }); }

  function onPickerClick(ev) {
    if (!guarding()) return;
    var path = ev.composedPath ? ev.composedPath() : [ev.target];
    var fi = fileInputFor(path[0]);
    if (fi) { ev.preventDefault(); blockPicker(fi); }
  }

  function guardPickers(win) {
    try {
      var proto = win.HTMLInputElement && win.HTMLInputElement.prototype;
      ["click", "showPicker"].forEach(function (m) {
        var orig = proto && proto[m];
        if (typeof orig !== "function") return;
        Object.defineProperty(proto, m, {
          configurable: true, writable: true,
          value: function () {
            if (guarding() && String(this.type).toLowerCase() === "file") { blockPicker(this); return undefined; }
            return orig.apply(this, arguments);
          },
        });
      });
      win.addEventListener("click", onPickerClick, true);
    } catch (e) {}
  }

  // The file input upload_file attaches to, and what it takes.
  function fileTarget(a) {
    var el = target(a), fi = uploadTarget(el);
    var res = { ok: true, ref: refFor(fi), name: accName(fi) || accName(el), multiple: !!fi.multiple, accept: cut(attr(fi, "accept"), 200), shown: shown(fi), count: fi.files ? fi.files.length : 0 };
    var at = res.shown ? fi : shown(el) ? el : null;
    if (at) { var p = aim(at); res.x = round(p.x); res.y = round(p.y); }
    return res;
  }

  // For the DevTools protocol (Windows): the input itself, for DOM.setFileInputFiles.
  function fileInputNode(ref) {
    var el = lookup(ref);
    return (el && (fileInputFor(el) || soleFileInput(el))) || null;
  }

  function fileState(a) { return { ok: true, names: fileNames(uploadTarget(target(a))) }; }

  // Where there's no DevTools protocol (macOS): files built from their bytes (base64) and put
  // into the input with a DataTransfer, then the input and change events a choice fires.
  function setFiles(a) {
    var fi = uploadTarget(target(a)), list = Array.isArray(a.files) ? a.files : [];
    if (!list.length) fail(ERR.noFiles);
    if (list.length > 1 && !fi.multiple) fail(ERR.oneFile);
    var win = winOf(fi);
    if (typeof win.DataTransfer !== "function" || typeof win.File !== "function") fail(ERR.cantAttach);
    var made = list.map(function (f) {
      var bin = null;
      try { bin = win.atob(String(f && f.data || "")); } catch (e) {}
      if (bin == null) fail(ERR.badData);
      var bytes = new win.Uint8Array(bin.length);
      for (var i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      return new win.File([bytes], String(f.name || "file"), { type: String(f.type || ""), lastModified: Date.now() });
    });
    var set = false;
    try {
      var dt = new win.DataTransfer();
      made.forEach(function (f) { dt.items.add(f); });
      fi.files = dt.files;
      set = !!fi.files && fi.files.length === made.length;
    } catch (e) {}
    if (!set) fail(ERR.cantAttach);
    fire(fi, "input", "Event", { bubbles: true, composed: true });
    fire(fi, "change", "Event", { bubbles: true });
    return { ok: true, names: fileNames(fi) };
  }

  // After a click or key: whether it tried to open a file picker (stopped). Ends the guard.
  function pickerCheck() {
    var b = picker.blocked;
    picker.blocked = null;
    picker.until = 0;
    return b ? { ok: true, blocked: true, ref: b.ref, name: b.name } : { ok: true, blocked: false };
  }

  // ------------------------------------------------------------------ what an action changed
  // watch() takes a baseline right before an action and observes the page; changes() says, once
  // the action has settled, what's different. Rust calls watch through locate / focusEditable
  // ({watch: true}), so the baseline is taken in the same call that finds the target.
  var WATCH_ATTRS = ["aria-checked", "checked", "aria-selected", "aria-expanded", "aria-pressed", "disabled", "open", "hidden", "value"];
  var DIALOG_SEL = "dialog[open],[role=dialog],[role=alertdialog]";
  var LIVE_SEL = "[role=status],[role=alert],[aria-live]";
  var MAX_RECORDS = 2000; // mutation records looked at in detail; the rest are only counted
  var WATCH_MAX_MS = 120000;

  function watchDocs(el) {
    var docs = [D], d = el && el.ownerDocument;
    if (d && d !== D) docs.push(d);
    return docs;
  }
  function queryAll(docs, sel) {
    var out = [];
    docs.forEach(function (d) { var l = d.querySelectorAll(sel); for (var i = 0; i < l.length; i++) out.push(l[i]); });
    return out;
  }
  function openDialogs(docs) { return queryAll(docs, DIALOG_SEL).filter(shown); }
  function liveTexts(docs) {
    var m = new Map();
    queryAll(docs, LIVE_SEL).forEach(function (e) { m.set(e, collapse(e.textContent)); });
    return m;
  }
  function checkedCount(docs) {
    var n = 0;
    queryAll(docs, "input[type=checkbox],[role=checkbox],[role=switch]").forEach(function (e) {
      if (tagOf(e) === "input" ? e.checked : attr(e, "aria-checked") === "true") n++;
    });
    return n;
  }
  function targetState(el) {
    if (!el || !el.isConnected) return null;
    var d = describe(el), s = {};
    if ("checked" in d) s.checked = d.checked;
    if ("expanded" in d) s.expanded = d.expanded;
    if ("value" in d) s.value = d.value;
    s.disabled = !!d.disabled;
    return s;
  }
  function controlsIn(box, max) {
    var out = [];
    eachEl(box, function (e) {
      if (out.length >= max) return false;
      if (isInteractive(e, tagOf(e), styleOf(e)) && shown(e)) out.push(brief(e));
    });
    return out;
  }
  function firstHeading(docs) {
    var h = queryAll([docs[0]], "h1,[role=heading][aria-level='1']")[0] || queryAll([docs[0]], "h2,h3,[role=heading]")[0];
    return h ? cut(collapse(textOf(h)), 120) : "";
  }

  function stopWatch() {
    var w = state.watch;
    if (!w) return;
    state.watch = null;
    clearTimeout(w.timer);
    w.observers.forEach(function (o) { o.disconnect(); });
  }

  function startWatch(el) {
    stopWatch();
    var docs = watchDocs(el), row = rowOf(el);
    var w = {
      token: "w" + (++state.watchSeq) + Math.random().toString(36).slice(2, 8),
      el: el || null, docs: docs, url: String(location.href), title: String(D.title || ""),
      dialogs: openDialogs(docs), live: liveTexts(docs), row: row, rowText: rowText(row),
      focus: deepActive(), checked: checkedCount(docs), state: targetState(el),
      count: 0, looked: 0, capped: false, removed: [], added: [], observers: [], last: now(),
    };
    var host = function () { return overlayUi && overlayUi.host; };
    var rowLike = function (n) { return n.nodeType === 1 && n !== host() && matches(n, ROW_SEL); };
    w.take = function (records) {
      w.count += records.length;
      if (records.length) w.last = now();
      for (var i = 0; i < records.length; i++) {
        if (w.looked >= MAX_RECORDS) { w.capped = true; return; }
        w.looked++;
        var r = records[i];
        if (r.type !== "childList") continue;
        for (var j = 0; j < r.removedNodes.length; j++) if (rowLike(r.removedNodes[j])) w.removed.push({ el: r.removedNodes[j], text: rowText(r.removedNodes[j]) });
        for (j = 0; j < r.addedNodes.length; j++) if (rowLike(r.addedNodes[j])) w.added.push(rowText(r.addedNodes[j]));
      }
    };
    docs.forEach(function (d) {
      var MO = (d.defaultView || W).MutationObserver;
      if (!MO) return;
      var o = new MO(function (records) {
        var h = host();
        w.take(h ? records.filter(function (r) { return r.target !== h && !Array.prototype.some.call(r.addedNodes, function (n) { return n === h; }); }) : records);
      });
      o.observe(d, { subtree: true, childList: true, attributes: true, attributeFilter: WATCH_ATTRS });
      w.observers.push(o);
    });
    w.timer = setTimeout(function () { if (state.watch === w) stopWatch(); }, WATCH_MAX_MS);
    state.watch = w;
    return w.token;
  }

  function watch(a) {
    var el = a.ref != null && a.ref !== "" ? lookup(a.ref) : null;
    return { ok: true, token: startWatch(el) };
  }

  // Between a batch's steps: has the page been quiet for a moment (120 ms), and how a box is now.
  var QUIET_MS = 120;
  function settled(a) {
    var w = state.watch;
    if (!w || w.token !== a.token) return { ok: true, fresh: true, url: String(location.href) };
    w.observers.forEach(function (o) { w.take(o.takeRecords()); });
    var res = { ok: true, quiet: now() - w.last >= QUIET_MS, url: String(location.href) };
    if (a.ref != null && a.ref !== "") {
      var el = resolve(a.ref, a.control);
      var ch = el ? checkedOf(el) : undefined;
      if (ch !== undefined) res.checked = ch;
      else if (!el) res.gone = true;
    }
    return res;
  }

  function changes(a) {
    var w = state.watch;
    var res = { ok: true, url: String(location.href), title: String(D.title || "") };
    if (!w || w.token !== a.token) {
      // A new document (the tab navigated), or a watch that was used up or replaced.
      res.fresh = true;
      res.heading = firstHeading([D]);
      return res;
    }
    w.observers.forEach(function (o) { w.take(o.takeRecords()); });
    stopWatch();
    var docs = w.docs, quiet = w.count === 0;
    if (res.url !== w.url) { res.heading = firstHeading(docs); quiet = false; }
    if (res.title !== w.title) quiet = false;
    // A dialog that opened, or the one that closed.
    var now = openDialogs(docs);
    var fresh = now.filter(function (d) { return w.dialogs.indexOf(d) < 0; });
    if (fresh.length) {
      var dlg = fresh[fresh.length - 1];
      res.dialog = { name: accName(dlg) || firstHeading([dlg]), controls: controlsIn(dlg, 6) };
    } else {
      var closed = w.dialogs.filter(function (d) { return now.indexOf(d) < 0; });
      if (closed.length) res.dialogClosed = cut(accName(closed[0]), 80);
    }
    // A live region that says something new (a toast).
    var live = liveTexts(docs), msg = null;
    live.forEach(function (text, el) { if (text && text !== w.live.get(el) && shown(el)) msg = el; });
    if (msg) {
      var controls = controlsIn(msg, 3);
      if (!controls.length && msg.parentElement) controls = controlsIn(msg.parentElement, 3);
      res.message = { text: cut(live.get(msg), 200), controls: controls };
    }
    // The target itself.
    if (w.el) {
      var after = targetState(w.el), t = {}, changed = false;
      if (!after || !shown(w.el)) { t.gone = true; changed = true; }
      else {
        t.gone = false;
        ["checked", "expanded", "value", "disabled"].forEach(function (k) {
          if (w.state && after[k] !== w.state[k] && after[k] !== undefined) { t[k] = after[k]; changed = true; }
        });
      }
      if (changed) res.target = t;
    }
    // Rows that left or joined a list (a row re-rendered as new nodes counts as neither).
    var removed = w.removed.map(function (r) { return r.text; });
    if (w.row && (!w.row.isConnected || !shown(w.row)) && !w.removed.some(function (r) { return r.el === w.row; })) removed.push(w.rowText);
    var added = w.added.slice();
    removed = removed.filter(function (t) { var i = added.indexOf(t); if (i < 0) return true; added.splice(i, 1); return false; });
    if (removed.length || added.length) res.list = { removed: removed.length, added: added.length, removedText: removed.slice(0, 3) };
    var checked = checkedCount(docs);
    if (checked !== w.checked) res.checkedCount = { before: w.checked, after: checked };
    var f = deepActive();
    if (f && f !== w.focus && f !== D.body && f !== D.documentElement && !(w.el && contains(w.el, f))) res.focus = brief(f);
    res.mutations = w.count;
    if (w.capped) res.capped = true;
    res.quiet = quiet && !res.dialog && !res.dialogClosed && !res.message && !res.target && !res.list && !res.checkedCount && !res.focus;
    return res;
  }

  // ------------------------------------------------------------------ the working highlight
  // What the agent is doing, drawn over the page: a ring around the element it acts on, with a
  // label, that follows the element and slides to the next one; the reading sweep; find's
  // outlines; batch ✓ badges; and a glow along the page's edges while the agent works in this
  // tab. All of it lives in one fixed host with a closed shadow root and pointer-events: none
  // (real clicks and elementFromPoint pass through), is left out of what the agent reads, and
  // never covers anything opaquely. Every entry point is fire-and-forget for Rust.
  var HOST_STYLE = [
    ["all", "initial"], ["display", "block"], ["position", "fixed"], ["left", "0"], ["top", "0"], ["width", "0"], ["height", "0"],
    ["margin", "0"], ["padding", "0"], ["border", "0"], ["overflow", "visible"], ["z-index", "2147483647"],
    ["pointer-events", "none"], ["visibility", "visible"], ["opacity", "1"], ["transform", "none"], ["filter", "none"],
  ];
  var RING_MS = { slide: 280, fade: 200, fadeReduced: 120, pulse: 300, idle: 1500, safety: 4000, glow: 30000, sweep: 600, sweepReduced: 400, flash: 1200 };
  var MAX_FLASH = 20, MAX_BADGES = 500, LABEL_CHARS = 40;
  var VERBS = { click: "Clicking", type: "Typing", choose: "Choosing", key: "Pressing", fail: "Couldn't click", paused: "Paused · you’re using this tab" };
  var FAILED = { click: "Couldn't click", type: "Couldn't type", choose: "Couldn't choose", key: "Couldn't press", fail: "Couldn't click" };
  var EASE = "cubic-bezier(0.2, 0.8, 0.2, 1)";
  var ACCENT = "linear-gradient(120deg, #9a7ef0, #4c9ff0)";
  var AMBER = "linear-gradient(120deg, #f2b45a, #e0892c)";
  var FONT = "600 12px/1 Inter, \"Segoe UI Variable Text\", \"Segoe UI\", system-ui, -apple-system, sans-serif";
  var PILL = "  height: 22px; display: inline-flex; align-items: center; padding: 0 9px; border-radius: 11px; white-space: nowrap;" +
    " background: linear-gradient(120deg, #d9c0fa, #b4bdf6 50%, #a3d8f8); color: #0a0a0a; font: " + FONT + "; letter-spacing: -.005em;" +
    " box-shadow: 0 0 0 1.5px #fff, 0 2px 4px rgba(0, 0, 0, .12), 0 6px 14px -4px rgba(40, 40, 90, .22);";
  // The host's own styles are set both inline and as :host !important rules; important rules
  // from inside a shadow root beat the page's, even its inline !important ones.
  var OVERLAY_CSS = [
    ":host { " + HOST_STYLE.map(function (p) { return p[0] + ": " + p[1] + " !important;"; }).join(" ") + " }",
    "* { pointer-events: none !important; box-sizing: border-box; }",
    ".all.shot { display: none; }",
    ".glow { position: fixed; inset: 0; opacity: 0; border: 2px solid transparent; border-image: " + ACCENT + " 1;",
    "  box-shadow: inset 0 0 18px rgba(110, 120, 240, .26); transition: opacity 300ms, filter 300ms; }",
    ".glow.on { opacity: 1; }",
    ".glow.on.paused { opacity: .55; filter: grayscale(1); }",
    // The 2 px gradient border is a masked ::before, so the inside keeps only the faint tint.
    ".ring { position: fixed; left: 0; top: 0; width: 0; height: 0; opacity: 0; border-radius: 8px; background: rgba(110, 120, 240, .08);",
    "  box-shadow: 0 0 0 1.5px #fff, 0 1px 2px 1px rgba(0, 0, 0, .2), 0 4px 10px rgba(40, 40, 90, .18);",
    "  transition: opacity " + RING_MS.fade + "ms; }",
    ".ring::before { content: \"\"; position: absolute; inset: 0; padding: 2px; border-radius: inherit; background: " + ACCENT + ";",
    "  -webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0); -webkit-mask-composite: xor;",
    "  mask: linear-gradient(#000 0 0) content-box exclude, linear-gradient(#000 0 0); }",
    ".ring.on { opacity: 1; }",
    ".ring.slide { transition: transform " + RING_MS.slide + "ms " + EASE + ", width " + RING_MS.slide + "ms " + EASE + ", height " + RING_MS.slide + "ms " + EASE +
      ", border-radius " + RING_MS.slide + "ms " + EASE + ", opacity " + RING_MS.fade + "ms; }",
    ".ring.pulse { animation: pulse " + RING_MS.pulse + "ms " + EASE + "; }",
    "@keyframes pulse { 40% { box-shadow: 0 0 0 1.5px #fff, inset 0 0 0 4px rgba(124, 110, 240, .4), 0 1px 2px 1px rgba(0, 0, 0, .2), 0 4px 10px rgba(40, 40, 90, .18); } }",
    ".ring.fail { background: rgba(232, 150, 50, .1); animation: shake 360ms ease-in-out; }",
    ".ring.fail::before { background: " + AMBER + "; }",
    "@keyframes shake { 20% { translate: -4px 0; } 40% { translate: 4px 0; } 60% { translate: -3px 0; } 80% { translate: 2px 0; } }",
    ".ring.on.paused { opacity: .5; filter: grayscale(1); }",
    ".tag { position: absolute; left: -2px; bottom: calc(100% + 4px);" + PILL + " }",
    ".ring.below .tag { bottom: auto; top: calc(100% + 4px); }",
    ".ring.right .tag { left: auto; right: -2px; }",
    ".ring.edge .tag { left: 8px; top: 8px; right: auto; bottom: auto; }",
    ".ring.fail .tag { background: linear-gradient(120deg, #fbe0b4, #f6c98a); }",
    ".bar { display: none; position: absolute; left: 5px; right: 5px; bottom: 2px; height: 2px; border-radius: 1px; background: " + ACCENT + ";",
    "  transform-origin: left center; transform: scaleX(0); }",
    ".ring.type .bar { display: block; animation: fill 700ms ease-out forwards; }",
    "@keyframes fill { to { transform: scaleX(1); } }",
    ".arrow { display: none; position: absolute; width: 0; height: 0; border: 5px solid transparent; }",
    ".ring.off .arrow { display: block; }",
    ".ring.off.down .arrow { left: calc(50% - 5px); top: 100%; border-top-color: #4c9ff0; }",
    ".ring.off.up .arrow { left: calc(50% - 5px); bottom: 100%; border-bottom-color: #9a7ef0; }",
    ".ring.off.left .arrow { top: calc(50% - 5px); right: 100%; border-right-color: #9a7ef0; }",
    ".ring.off.right .arrow { top: calc(50% - 5px); left: 100%; border-left-color: #4c9ff0; }",
    ".sweep { position: fixed; inset: 0; background: linear-gradient(to bottom, rgba(124, 140, 240, 0), rgba(124, 140, 240, .13), rgba(124, 140, 240, 0)) no-repeat;",
    "  background-size: 100% 160px; background-position: 0 -160px; animation: sweep " + RING_MS.sweep + "ms ease-in-out forwards; }",
    "@keyframes sweep { from { background-position: 0 -160px; } to { background-position: 0 100vh; } }",
    ".sweep.still { animation: none; background: rgba(124, 140, 240, .06); }",
    ".sweep .tag { left: 50%; top: 10px; bottom: auto; translate: -50% 0; }",
    ".flash { position: fixed; left: 0; top: 0; border: 1.5px solid rgba(124, 110, 240, .75); border-radius: 4px; background: rgba(124, 110, 240, .06);",
    "  animation: flash " + RING_MS.flash + "ms ease-in forwards; }",
    "@keyframes flash { 70% { opacity: 1; } to { opacity: 0; } }",
    ".badge { position: fixed; left: 0; top: 0; width: 14px; height: 14px; border-radius: 50%; background: " + ACCENT + "; color: #fff;",
    "  font: 700 9px/14px system-ui, sans-serif; text-align: center; box-shadow: 0 0 0 1.5px #fff, 0 1px 3px rgba(0, 0, 0, .25); }",
    "@media (prefers-reduced-motion: reduce) {",
    "  .ring, .ring.slide { transition: opacity " + RING_MS.fadeReduced + "ms !important; }",
    "  .ring.pulse, .ring.fail, .ring.type .bar, .flash { animation: none !important; }",
    "  .ring.type .bar { transform: none; }",
    "  .sweep { animation: none !important; background: rgba(124, 140, 240, .06); }",
    "}",
  ].join("\n");

  // The ring's state: what it's on, how it got there and its timers.
  var hl = freshRing();
  function freshRing() {
    return { el: null, edge: false, mode: "", keep: false, active: false, shown: false, paused: false, pending: false, box: null, key: "", timer: 0, slideTimer: 0, jumpTimer: 0, pulseTimer: 0 };
  }

  function reducedMotion() {
    try { return !!W.matchMedia && W.matchMedia("(prefers-reduced-motion: reduce)").matches; } catch (e) { return false; }
  }
  function viewport() {
    var de = D.documentElement;
    return { w: (de && de.clientWidth) || W.innerWidth, h: (de && de.clientHeight) || W.innerHeight };
  }
  function el(tag, cls) { var e = D.createElement(tag); if (cls) e.className = cls; return e; }

  // Built with DOM calls (no innerHTML, for Trusted Types pages) and styled with a constructed
  // stylesheet (not subject to the page's style-src CSP), in a closed shadow root.
  function overlay() {
    if (overlayUi && overlayUi.host.isConnected) return overlayUi;
    var de = D.documentElement;
    if (!de) fail(ERR.noDocument);
    clearOverlayTimers();
    var host = D.createElement("div");
    HOST_STYLE.forEach(function (p) { host.style.setProperty(p[0], p[1], "important"); });
    host.setAttribute("aria-hidden", "true");
    var root = host.attachShadow({ mode: "closed" });
    var sheetDone = false;
    try {
      if (W.CSSStyleSheet && "adoptedStyleSheets" in root) {
        var sheet = new W.CSSStyleSheet();
        sheet.replaceSync(OVERLAY_CSS);
        root.adoptedStyleSheets = [sheet];
        sheetDone = true;
      }
    } catch (e) {}
    if (!sheetDone) { var st = D.createElement("style"); st.textContent = OVERLAY_CSS; root.appendChild(st); }
    var all = el("div", "all"), glowEl = el("div", "glow"), marks = el("div", "marks"), ring = el("div", "ring");
    var bar = el("span", "bar"), tag = el("span", "tag"), arrow = el("span", "arrow");
    ring.appendChild(bar);
    ring.appendChild(tag);
    ring.appendChild(arrow);
    all.appendChild(glowEl);
    all.appendChild(marks);
    all.appendChild(ring);
    root.appendChild(all);
    de.appendChild(host);
    overlayUi = { host: host, all: all, glow: glowEl, marks: marks, ring: ring, tag: tag, sweep: null, flashes: [], badges: [], raf: 0,
      glowOn: false, glowPaused: false, glowTimer: 0, sweepTimer: 0, flashTimer: 0 };
    hl = freshRing();
    return overlayUi;
  }

  function clearOverlayTimers() {
    clearTimeout(hl.timer); clearTimeout(hl.slideTimer); clearTimeout(hl.jumpTimer); clearTimeout(hl.pulseTimer);
    if (!overlayUi) return;
    clearTimeout(overlayUi.glowTimer); clearTimeout(overlayUi.sweepTimer); clearTimeout(overlayUi.flashTimer);
    if (overlayUi.raf && W.cancelAnimationFrame) W.cancelAnimationFrame(overlayUi.raf);
    overlayUi.raf = 0;
  }

  // Stay above layers the page added after ours (the same z-index paints in tree order).
  function onTop(ui) {
    var de = D.documentElement;
    if (de && de.lastElementChild !== ui.host) de.appendChild(ui.host);
  }

  // An element's box in the top window's viewport.
  function boxOf(e) {
    var r = e.getBoundingClientRect(), off = frameOffset(winOf(e));
    return { x: r.left + off.x, y: r.top + off.y, w: r.width, h: r.height };
  }
  function present(e) {
    return !!e && e.isConnected && !!(e.ownerDocument && e.ownerDocument.defaultView) && hasArea(e);
  }

  // 4 px outside the element, at least 24 px across, clipped to the viewport; an element
  // entirely off screen gets a small ring on the nearest edge with an arrow pointing to it.
  function ringBox(t) {
    var b = { x: t.x - 4, y: t.y - 4, w: t.w + 8, h: t.h + 8, off: "" };
    if (b.w < 24) { b.x -= (24 - b.w) / 2; b.w = 24; }
    if (b.h < 24) { b.y -= (24 - b.h) / 2; b.h = 24; }
    var v = viewport(), cx = b.x + b.w / 2, cy = b.y + b.h / 2;
    var clampX = function (x) { return Math.max(14, Math.min(v.w - 14, x)); };
    var clampY = function (y) { return Math.max(14, Math.min(v.h - 14, y)); };
    if (b.y + b.h <= 0) return { x: clampX(cx) - 12, y: 2, w: 24, h: 24, off: "up", c: { x: cx, y: cy } };
    if (b.y >= v.h) return { x: clampX(cx) - 12, y: v.h - 26, w: 24, h: 24, off: "down", c: { x: cx, y: cy } };
    if (b.x + b.w <= 0) return { x: 2, y: clampY(cy) - 12, w: 24, h: 24, off: "left", c: { x: cx, y: cy } };
    if (b.x >= v.w) return { x: v.w - 26, y: clampY(cy) - 12, w: 24, h: 24, off: "right", c: { x: cx, y: cy } };
    // Partly on screen: only the part that shows.
    var x0 = Math.max(b.x, 1), y0 = Math.max(b.y, 1), x1 = Math.min(b.x + b.w, v.w - 1), y1 = Math.min(b.y + b.h, v.h - 1);
    return { x: x0, y: y0, w: Math.max(x1 - x0, 24), h: Math.max(y1 - y0, 24), off: "", c: { x: cx, y: cy } };
  }
  function edgeBox() {
    var v = viewport();
    return { x: 3, y: 3, w: v.w - 6, h: v.h - 6, off: "", c: { x: v.w / 2, y: v.h / 2 } };
  }
  function radiusFor(e, t) {
    if (!e) return 10;
    var v = String(styleOf(e).borderTopLeftRadius || "0"), n = parseFloat(v) || 0;
    if (/%/.test(v)) n = Math.min(t.w, t.h) * n / 100;
    return Math.min(n + 4, 14);
  }

  // The ring's box now, from its element (or the page edge). Null when the element is gone.
  function ringNow() {
    if (hl.edge) return edgeBox();
    if (!present(hl.el)) return null;
    var t = boxOf(hl.el), b = ringBox(t);
    b.r = b.off ? 12 : radiusFor(hl.el, t);
    return b;
  }

  // Label placement and the off-screen arrow, from the box.
  function placeClasses(b) {
    var ring = overlayUi.ring, v = viewport();
    ring.classList.toggle("off", !!b.off);
    ["up", "down", "left", "right"].forEach(function (d) { ring.classList.toggle(d, b.off === d); });
    var tagW = overlayUi.tag.offsetWidth || 0;
    ring.classList.toggle("below", !hl.edge && b.y < 30);
    ring.classList.toggle("right", !hl.edge && b.x + tagW > v.w - 8);
  }
  function move(b) {
    var s = overlayUi.ring.style;
    s.transform = "translate(" + round(b.x) + "px, " + round(b.y) + "px)";
    s.width = round(b.w) + "px";
    s.height = round(b.h) + "px";
    s.borderRadius = round(b.r == null ? 10 : b.r) + "px";
    hl.box = b;
    hl.key = [round(b.x), round(b.y), round(b.w), round(b.h), b.off].join(",");
  }

  // The frame loop: while the ring is on (or batch badges are up), keep them on their elements.
  // It writes only when something moved, and stops by itself when there's nothing to follow.
  function kick() {
    if (overlayUi && !overlayUi.raf) overlayUi.raf = W.requestAnimationFrame(frame);
  }
  function frame() {
    var ui = overlayUi;
    if (!ui) return;
    ui.raf = 0;
    var keep = false;
    if (hl.shown && !hl.pending) {
      var b = ringNow();
      if (!b) fadeRing();
      else {
        keep = true;
        var key = [round(b.x), round(b.y), round(b.w), round(b.h), b.off].join(",");
        if (key !== hl.key) { placeClasses(b); move(b); }
      }
    } else if (hl.shown) keep = true;
    if (ui.badges.length) { keep = true; placeBadges(); }
    if (keep && ui.host.isConnected) ui.raf = W.requestAnimationFrame(frame);
  }

  function fadeRing() {
    if (!overlayUi) return;
    clearTimeout(hl.timer); clearTimeout(hl.slideTimer); clearTimeout(hl.jumpTimer); clearTimeout(hl.pulseTimer);
    overlayUi.ring.classList.remove("on", "slide", "pulse", "jump");
    hl = freshRing();
  }
  function arm(ms) {
    clearTimeout(hl.timer);
    hl.timer = setTimeout(fadeRing, ms);
  }

  function ringLabel(a, mode, e) {
    if (mode === "paused") return VERBS.paused;
    var verb = cut(collapse(a.label), LABEL_CHARS) || VERBS[mode];
    var p = a.progress;
    if (p && typeof p === "object" && isFinite(Number(p.i)) && isFinite(Number(p.n))) return verb + " · " + Math.floor(p.i) + " of " + Math.floor(p.n);
    var detail = collapse(a.detail);
    if (detail) return verb + " · " + cut(detail, LABEL_CHARS);
    if (e && mode !== "key" && mode !== "fail") {
      var name = accName(e);
      if (name) return verb + " · " + cut(name, LABEL_CHARS);
    }
    return verb;
  }

  // highlight({ref, mode, label, detail, progress: {i, n}, keepDone}): the ring on the element
  // `ref` (for "key" without a ref: the focused element, or the page edge), labelled
  // "<label> · <detail, the progress or the element's name>". keepDone: a batch step; it gets a
  // ✓ badge when it's done, and badges stay until a highlight without keepDone or highlightHide.
  // {mode: "paused"} without a ref dims what's showing: "Paused · you're using this tab".
  function highlight(a) {
    var mode = VERBS[a.mode] ? a.mode : "click";
    var e = null, edge = false;
    if (a.ref != null && a.ref !== "") e = target(a);
    else if (mode === "paused" && overlayUi && hl.shown) return pauseRing();
    else if (mode === "key") {
      e = deepActive();
      var doc = e && e.ownerDocument;
      if (!e || !doc || e === doc.body || e === doc.documentElement) { e = null; edge = true; }
    } else edge = true;
    var ui = overlay();
    onTop(ui);
    if (!a.keepDone && ui.badges.length) clearBadges();
    var ring = ui.ring, wasOn = hl.shown && !hl.pending;
    var from = hl.box;
    clearTimeout(hl.slideTimer); clearTimeout(hl.jumpTimer); clearTimeout(hl.pulseTimer);
    hl.el = e;
    hl.edge = edge;
    hl.mode = mode;
    hl.keep = !!a.keepDone;
    hl.active = mode !== "paused";
    hl.paused = mode === "paused";
    hl.pending = false;
    hl.shown = true;
    var text = ringLabel(a, mode, e);
    ui.tag.textContent = text;
    ring.className = "ring " + mode + (edge ? " edge" : "") + (mode === "paused" ? " paused" : "");
    var b = ringNow() || edgeBox();
    if (!b.c) b.c = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
    var v = viewport(), reduced = reducedMotion();
    placeClasses(b);
    if (!wasOn) {
      // Place it without animating from wherever it was, then fade in.
      move(b);
      void ring.offsetWidth;
      ring.classList.add("on");
    } else {
      var fc = from && from.c ? from.c : { x: 0, y: 0 };
      var far = Math.abs(b.c.y - fc.y) > v.h || Math.abs(b.c.x - fc.x) > v.w;
      if (far || reduced) {
        // Fade out, move, fade in.
        ring.classList.add("jump");
        hl.pending = true;
        hl.jumpTimer = setTimeout(function () {
          hl.pending = false;
          var now = ringNow();
          if (!now) return fadeRing();
          placeClasses(now);
          move(now);
          void ring.offsetWidth;
          ring.classList.add("on");
          ring.classList.remove("jump");
        }, reduced ? RING_MS.fadeReduced : RING_MS.fade);
      } else {
        ring.classList.add("on", "slide");
        move(b);
        hl.slideTimer = setTimeout(function () { ring.classList.remove("slide"); }, RING_MS.slide + 20);
      }
    }
    if (mode === "click" && !reduced) {
      ring.classList.remove("pulse");
      void ring.offsetWidth;
      ring.classList.add("pulse");
      hl.pulseTimer = setTimeout(function () { ring.classList.remove("pulse"); }, RING_MS.pulse + 20);
    }
    if (hl.paused) clearTimeout(hl.timer);
    else arm(RING_MS.safety);
    kick();
    return { ok: true, label: text, x: round(b.x), y: round(b.y), width: round(b.w), height: round(b.h) };
  }

  function pauseRing() {
    var ring = overlayUi.ring;
    clearTimeout(hl.timer);
    hl.active = false;
    hl.paused = true;
    ring.classList.remove("pulse", "fail");
    ring.classList.add("paused");
    overlayUi.tag.textContent = VERBS.paused;
    var b = hl.box;
    if (b) placeClasses(b);
    return { ok: true, label: VERBS.paused };
  }

  // highlightDone({ok}): the step the ring is on finished. Success leaves the ring until 1.5 s
  // without a new step (and gives a batch item its ✓); failure turns it amber with "Couldn't …"
  // first. With nothing showing, it does nothing.
  function highlightDone(a) {
    if (!overlayUi || !hl.shown || !hl.active) return { ok: true, shown: false };
    hl.active = false;
    var ring = overlayUi.ring;
    if (a.ok === false) {
      ring.classList.remove("pulse");
      ring.classList.add("fail");
      overlayUi.tag.textContent = FAILED[hl.mode] || FAILED.click;
      if (hl.box) placeClasses(hl.box);
    } else if (hl.keep && present(hl.el)) addBadge(hl.el);
    arm(RING_MS.idle);
    return { ok: true, shown: true };
  }

  function addBadge(e) {
    var ui = overlayUi;
    if (ui.badges.length >= MAX_BADGES) return;
    for (var i = 0; i < ui.badges.length; i++) if (ui.badges[i].el === e) return;
    var node = el("span", "badge");
    node.textContent = "✓";
    ui.marks.appendChild(node);
    ui.badges.push({ el: e, node: node, key: "" });
    placeBadges();
    kick();
  }
  function placeBadges() {
    overlayUi.badges.forEach(function (bd) {
      if (!present(bd.el)) { bd.node.style.display = "none"; bd.key = ""; return; }
      var t = boxOf(bd.el), key = round(t.x) + "," + round(t.y);
      if (key === bd.key) return;
      bd.key = key;
      bd.node.style.display = "";
      bd.node.style.transform = "translate(" + round(t.x - 10) + "px, " + round(t.y - 10) + "px)"; // centred just outside the corner
    });
  }
  function clearBadges() {
    var ui = overlayUi;
    if (!ui) return;
    ui.badges.forEach(function (bd) { bd.node.remove(); });
    ui.badges = [];
  }

  // sweep({label}): a soft band down the visible page once, with "Reading" at the top.
  function sweep(a) {
    var ui = overlay();
    onTop(ui);
    if (ui.sweep) ui.sweep.remove();
    var reduced = reducedMotion();
    var s = el("div", "sweep" + (reduced ? " still" : "")), tag = el("span", "tag");
    tag.textContent = cut(collapse(a.label), LABEL_CHARS) || "Reading";
    s.appendChild(tag);
    ui.all.insertBefore(s, ui.marks);
    ui.sweep = s;
    clearTimeout(ui.sweepTimer);
    ui.sweepTimer = setTimeout(function () {
      if (ui.sweep === s) { s.remove(); ui.sweep = null; }
    }, (reduced ? RING_MS.sweepReduced : RING_MS.sweep) + 50);
    return { ok: true };
  }

  // flash({refs}): faint outlines on what find found, for 1.2 s (at most 20).
  function flash(a) {
    var ui = overlay();
    onTop(ui);
    ui.flashes.forEach(function (f) { f.remove(); });
    ui.flashes = [];
    var refs = Array.isArray(a.refs) ? a.refs : [];
    for (var i = 0; i < refs.length && ui.flashes.length < MAX_FLASH; i++) {
      var e = lookup(refs[i]);
      if (!present(e)) continue;
      var t = boxOf(e), f = el("div", "flash");
      f.style.transform = "translate(" + round(t.x - 2) + "px, " + round(t.y - 2) + "px)";
      f.style.width = round(t.w + 4) + "px";
      f.style.height = round(t.h + 4) + "px";
      ui.marks.appendChild(f);
      ui.flashes.push(f);
    }
    var mine = ui.flashes.slice();
    clearTimeout(ui.flashTimer);
    ui.flashTimer = setTimeout(function () {
      mine.forEach(function (f) { f.remove(); });
      if (ui.flashes[0] === mine[0]) ui.flashes = [];
    }, RING_MS.flash);
    return { ok: true, shown: ui.flashes.length };
  }

  // glow({on, paused}): the edge glow while the agent works in this tab; grey while paused.
  // It goes after 30 s without any agent call (a lost tab, a crash) and comes back with the next.
  function glow(a) {
    var ui = overlay();
    onTop(ui);
    ui.glowOn = a.on !== false;
    ui.glowPaused = ui.glowOn && !!a.paused;
    ui.glow.classList.toggle("on", ui.glowOn);
    ui.glow.classList.toggle("paused", ui.glowPaused);
    armGlow();
    if (watching()) hookAll();
    return { ok: true };
  }
  function armGlow() {
    var ui = overlayUi;
    clearTimeout(ui.glowTimer);
    if (!ui.glowOn || ui.glowPaused) return;
    ui.glowTimer = setTimeout(function () {
      ui.glow.classList.remove("on");
      clearBadges();
    }, RING_MS.glow);
  }
  // Every agent call: a glow that timed out comes back.
  function touched() {
    var ui = overlayUi;
    if (!ui || !ui.glowOn) return;
    if (watching()) hookAll();
    if (!ui.host.isConnected) return;
    ui.glow.classList.add("on");
    armGlow();
  }

  // highlightHide(): everything goes (ring, glow, badges, outlines, sweep).
  // highlightHide({forShot: true}): hidden at once for a screenshot, everything kept, until
  // highlightRestore().
  function highlightHide(a) {
    var ui = overlayUi;
    if (!ui) return { ok: true };
    if (a.forShot) { ui.all.classList.add("shot"); return { ok: true }; }
    fadeRing();
    clearOverlayTimers();
    clearBadges();
    ui.flashes.forEach(function (f) { f.remove(); });
    ui.flashes = [];
    if (ui.sweep) { ui.sweep.remove(); ui.sweep = null; }
    ui.glowOn = ui.glowPaused = false;
    ui.glow.classList.remove("on", "paused");
    ui.all.classList.remove("shot");
    return { ok: true };
  }
  function highlightRestore() {
    if (overlayUi) overlayUi.all.classList.remove("shot");
    return { ok: true };
  }

  // ------------------------------------------------------------------ the user in the tab (07)
  // While the glow is on and not paused, a click or typing by the user in this page (or a
  // same-origin frame) tells the browser, which pauses the agent. Scrolling, moving the mouse,
  // selecting text and copying don't count. Only trusted events count; the agent's own input on
  // Windows (DevTools protocol) is trusted too, so Rust calls expect({ms}) before each click or
  // key and trusted input is ignored until then. On macOS the agent's input is synthetic anyway.
  var USER_INPUT = '{"type":"userInput"}';
  var INPUT_EVERY_MS = 500;
  var EXPECT_MAX_MS = 5000;
  var IDLE_KEYS = { Shift: 1, Control: 1, Alt: 1, Meta: 1, AltGraph: 1, CapsLock: 1, NumLock: 1, ScrollLock: 1, Fn: 1, OS: 1,
    ArrowUp: 1, ArrowDown: 1, ArrowLeft: 1, ArrowRight: 1, PageUp: 1, PageDown: 1, Home: 1, End: 1, Unidentified: 1, Dead: 1 };
  var ACTION_KEYS = { Enter: 1, Escape: 1, Backspace: 1, Delete: 1, Tab: 1 };
  var watch = { until: 0, last: -1e9, down: false, hooked: typeof WeakSet === "function" ? new WeakSet() : null };

  function watching() { var ui = overlayUi; return !!(ui && ui.glowOn && !ui.glowPaused); }
  // Listeners on this document and its same-origin frames' (new frames get theirs at the next call).
  function hookAll() {
    (function walk(doc, depth) {
      hookDoc(doc);
      if (depth > 4) return;
      var frames = doc.querySelectorAll("iframe, frame");
      for (var i = 0; i < frames.length && i < 50; i++) {
        var d = frameDoc(frames[i]);
        if (d) walk(d, depth + 1);
      }
    })(D, 0);
  }
  function hookDoc(doc) {
    if (!watch.hooked || watch.hooked.has(doc)) return;
    watch.hooked.add(doc);
    try {
      doc.addEventListener("pointerdown", onUserDown, true);
      doc.addEventListener("pointerup", onUserUp, true);
      doc.addEventListener("keydown", onUserKey, true);
    } catch (e) {}
  }
  function userEvent(e) { return e.isTrusted === true && watching() && now() >= watch.until; }
  function onUserDown(e) {
    watch.down = userEvent(e) && e.button === 0 && !onScrollbar(e);
  }
  // Counted when the button comes up: a drag that selected text doesn't count.
  function onUserUp(e) {
    if (!watch.down || !userEvent(e)) return;
    watch.down = false;
    var sel = null;
    try { sel = winOf(e.target).getSelection(); } catch (x) {}
    if (sel && !sel.isCollapsed) return;
    userInput();
  }
  function onUserKey(e) {
    if (userEvent(e) && keyCounts(e)) userInput();
  }
  function keyCounts(e) {
    var k = String(e.key || "");
    if (!k || IDLE_KEYS[k]) return false;
    var mod = e.ctrlKey || e.metaKey;
    var t = (e.composedPath && e.composedPath()[0]) || e.target;
    if (t && t.nodeType === 1 && (isEditable(t) || editingHost(t) || tagOf(t) === "select")) {
      // Copying or selecting all changes nothing.
      return !(mod && /^[ac]$/i.test(k));
    }
    if (mod) return false;
    if (k === " " || k === "Spacebar") return !(t === t.ownerDocument.body || t === t.ownerDocument.documentElement);
    return k.length === 1 || !!ACTION_KEYS[k];
  }
  // A press on the page's or a box's scrollbar is scrolling.
  function onScrollbar(e) {
    var t = e.target;
    if (!t || t.nodeType !== 1) return false;
    var root = t.ownerDocument.documentElement;
    if (e.clientX >= root.clientWidth || e.clientY >= root.clientHeight) return true;
    var scrolls = t.scrollHeight > t.clientHeight || t.scrollWidth > t.clientWidth;
    return scrolls && t.clientWidth > 0 && (e.offsetX >= t.clientWidth || e.offsetY >= t.clientHeight);
  }
  function userInput() {
    var t = now();
    if (t - watch.last < INPUT_EVERY_MS) return;
    watch.last = t;
    var post = hostPost();
    if (post) { try { post(USER_INPUT); } catch (e) {} }
  }
  // WebView2's chrome.webview, or wry's window.ipc (WebKit).
  function hostPost() {
    try {
      var wv = W.chrome && W.chrome.webview;
      if (wv && typeof wv.postMessage === "function") return function (m) { wv.postMessage(m); };
    } catch (e) {}
    try {
      var ipc = W.ipc;
      if (ipc && typeof ipc.postMessage === "function") return function (m) { ipc.postMessage(m); };
    } catch (e) {}
    return null;
  }
  // expect({ms}): the agent's own trusted input is coming; ignore input until then.
  function expect(a) {
    watch.until = now() + int(a.ms, 1500, 0, EXPECT_MAX_MS);
    return { ok: true };
  }

  // ------------------------------------------------------------------ saved sign-ins (15)
  // Rust finds the form here, then fills each field from the credential store: focusField and
  // real typing (checked with fieldState's length), or fillSecret. Values only ever come in;
  // no call returns one, and fields filled this way read back as "[hidden]".
  var SECRET_ERR = {
    noLogin: "There's no sign-in form on this page.",
    newPassword: "This page asks for a new password (signing up or changing it), so no saved sign-in is filled here. Ask the user with ask_user_to.",
    crossLogin: "The sign-in form is in a frame from another site, so a saved sign-in can't be filled there. Ask the user to sign in with ask_user_to.",
    noCode: "There's no one-time code field on this page. Give its ref.",
    notCode: "That isn't a field a code can go in.",
    noCard: "There's no card form on this page.",
    crossCard: "The card form is in a frame from another site (often the payment provider's), so a saved card can't be filled there. Ask the user with ask_user_to.",
    notField: "That isn't a field a saved value can go in.",
    noOption: "No option in that list matches the saved card.",
    tooLong: "The saved value is longer than that field allows.",
    refused: "The page didn't take the saved value.",
    failed: "The field couldn't be filled.",
  };
  var LOGIN_TYPES = { "": 1, text: 1, email: 1, tel: 1 };
  var NEXT_RE = /^(log\s*in|log\s*on|sign\s*in|sign\s*on|next|continue|submit|verify|go|enter|ok)\b/i;
  var USER_RE = /\b(user\s*(name|id)?|login|log\s*in|identifier|account|sign\s*in)\b/i;
  var CODE_RE = /\b(otp|one\s*time|totp|2fa|mfa|two\s*factor|two\s*step|verification\s*code|auth(entication|enticator)?\s*code|passcode)\b/i;
  var LOGIN_FRAME_RE = /log\s*-?\s*[io]n|sign\s*-?\s*[io]n|auth|account|sso|identity|password/i;
  var CARD_FRAME_RE = /pay|card|checkout|billing|stripe|braintree|adyen|cvc|cvv/i;
  function foreign(s, re) { return s.crossFrames.some(function (h) { return re.test(h); }); }
  var CC_FIELDS = { "cc-name": "name", "cc-number": "number", "cc-exp": "exp", "cc-exp-month": "exp-month", "cc-exp-year": "exp-year", "cc-csc": "csc" };

  function fieldWords(el) {
    return [attr(el, "name"), el.id, attr(el, "placeholder"), attr(el, "aria-label"), accName(el)].join(" ").replace(/[_\-.]+/g, " ");
  }
  function inputType(el) { return String(el.type || "").toLowerCase(); }
  function autocompleteOf(el) { return attr(el, "autocomplete").toLowerCase().split(/\s+/); }
  function hasToken(el, token) { return autocompleteOf(el).indexOf(token) >= 0; }
  // On the page for the user to see: not hidden, not moved off the page (honeypots), not tiny.
  function onPage(el) {
    if (!shown(el)) return false;
    var r = el.getBoundingClientRect(), win = winOf(el);
    return r.right + win.scrollX > 0 && r.bottom + win.scrollY > 0 && r.width >= 4 && r.height >= 4;
  }
  function fillable(el) { return onPage(el) && !isDisabled(el) && !el.readOnly; }
  function inSearch(el) { return !!(el.closest && el.closest("[role=search]")) || inputType(el) === "search"; }
  function before(a, b) { return !!(a.compareDocumentPosition(b) & 4); }
  function originOf(el) { return winOf(el).location.origin; }

  // Every usable field and button, and what frames from other sites say they are.
  function survey() {
    var out = { inputs: [], buttons: [], crossFrames: [] };
    eachEl(D.documentElement, function (el) {
      var t = tagOf(el);
      if ((t === "iframe" || t === "frame") && !frameDoc(el) && shown(el)) {
        var r = el.getBoundingClientRect();
        if (r.width >= 100 && r.height >= 40) out.crossFrames.push([attr(el, "src"), attr(el, "title"), attr(el, "name"), attr(el, "aria-label"), el.id].join(" "));
      }
      if ((t === "input" || t === "select" || t === "textarea") && inputType(el) !== "hidden" && fillable(el)) out.inputs.push(el);
      else if ((t === "button" || roleAttr(el) === "button" || (t === "input" && BUTTON_TYPES[inputType(el)])) && onPage(el) && !isDisabled(el)) out.buttons.push(el);
    });
    return out;
  }
  function scopeOf(el) { return formOf(el) || el.ownerDocument; }
  function inScope(scope, el) { return scope.nodeType === 9 ? el.ownerDocument === scope : contains(scope, el); }

  // The button that sends what was filled: the form's submit button, or the first sign-in-like
  // button after the last field.
  function submitFor(s, last) {
    var scope = scopeOf(last), named = null;
    for (var i = 0; i < s.buttons.length; i++) {
      var b = s.buttons[i];
      if (!inScope(scope, b) || !before(last, b)) continue;
      if (formOf(last) && isSubmitter(b) && formOf(b) === formOf(last)) return b;
      if (!named && NEXT_RE.test(accName(b))) named = b;
    }
    return named;
  }
  function slot(el) { return el ? { ref: refFor(el), select: tagOf(el) === "select" } : null; }
  function submitSlot(b) { return b ? { ref: refFor(b), name: accName(b) } : null; }

  function isPasswordInput(el) { return tagOf(el) === "input" && (inputType(el) === "password" || isPasswordField(el)); }

  // loginForm(): {ok, origin, username: {ref}|null, password: {ref}|null, submit: {ref, name}|null}.
  // A page asking only for the username (the first of two steps) gives no password.
  function loginForm() {
    var s = survey(), pws = [], fresh = 0;
    s.inputs.forEach(function (el) {
      if (!isPasswordInput(el)) return;
      if (hasToken(el, "new-password")) fresh++;
      else pws.push(el);
    });
    // Two password fields in one form with neither marked current: a sign-up with "repeat it".
    pws = pws.filter(function (p) {
      if (hasToken(p, "current-password")) return true;
      return !pws.some(function (q) { return q !== p && scopeOf(q) === scopeOf(p) && !hasToken(q, "current-password"); });
    });
    var pw = null;
    for (var i = 0; i < pws.length && !pw; i++) if (hasToken(pws[i], "current-password")) pw = pws[i];
    if (!pw) pw = pws[0] || null;
    var user = null;
    if (pw) {
      var scope = scopeOf(pw), cands = s.inputs.filter(function (el) {
        return tagOf(el) === "input" && LOGIN_TYPES[inputType(el)] && !isPasswordInput(el) && inScope(scope, el) && before(el, pw) && !inSearch(el);
      });
      for (i = 0; i < cands.length && !user; i++) if (hasToken(cands[i], "username")) user = cands[i];
      if (!user) user = cands[cands.length - 1] || null;
    } else {
      for (i = 0; i < s.inputs.length && !user; i++) {
        var el = s.inputs[i];
        if (tagOf(el) !== "input" || !LOGIN_TYPES[inputType(el)] || inSearch(el)) continue;
        if (hasToken(el, "username") || (!hasToken(el, "email") && USER_RE.test(fieldWords(el)))) user = el;
      }
      if (!user) {
        if (fresh) fail(SECRET_ERR.newPassword);
        if (foreign(s, LOGIN_FRAME_RE)) fail(SECRET_ERR.crossLogin, { crossOrigin: true });
        fail(SECRET_ERR.noLogin);
      }
    }
    var sub = submitFor(s, pw || user);
    return { ok: true, origin: originOf(pw || user), username: slot(user), password: slot(pw), submit: submitSlot(sub) };
  }

  function isCodeField(el) {
    return tagOf(el) === "input" && hasToken(el, "one-time-code");
  }

  // codeField({ref?}): {ok, origin, code: {ref}}: the one-time code field, or the one given.
  function codeField(a) {
    var el = null;
    if (a.ref != null && a.ref !== "") {
      el = target(a);
      if (tagOf(el) !== "input" || !TEXT_TYPES[inputType(el)] || isPaymentField(el, accName(el))) fail(SECRET_ERR.notCode);
      if (isDisabled(el)) fail(ERR.disabled);
    } else {
      var s = survey(), i;
      for (i = 0; i < s.inputs.length && !el; i++) if (isCodeField(s.inputs[i])) el = s.inputs[i];
      for (i = 0; i < s.inputs.length && !el; i++) {
        var c = s.inputs[i];
        if (tagOf(c) === "input" && TEXT_TYPES[inputType(c)] && !isPasswordInput(c) && CODE_RE.test(fieldWords(c)) && !isPaymentField(c, accName(c))) el = c;
      }
      if (!el) fail(SECRET_ERR.noCode);
    }
    return { ok: true, origin: originOf(el), code: slot(el) };
  }

  function cardFieldOf(el) {
    var ac = autocompleteOf(el);
    for (var i = ac.length - 1; i >= 0; i--) if (CC_FIELDS[ac[i]]) return CC_FIELDS[ac[i]];
    var h = fieldWords(el).toLowerCase();
    if (/\b(card\s*(number|no)|cc\s*num|cardnumber)\b/.test(h)) return "number";
    if (/\b(cvc|cvv|csc|cvn|security\s*code)\b/.test(h)) return "csc";
    if (/\b(name\s*on\s*card|card\s*holder|cardholder|cc\s*name)\b/.test(h)) return "name";
    if (/\bexp/.test(h)) return /month|\bmm\b/.test(h) && !/yy/.test(h) ? "exp-month" : /year|\byy(yy)?\b/.test(h) && !/mm/.test(h) ? "exp-year" : "exp";
    return "";
  }

  // cardForm(): {ok, origin, fields: [{ref, field, select}]}: the card's fields in the form that
  // holds its number, in page order, one of each.
  function cardForm() {
    var s = survey(), found = s.inputs.map(function (el) { return [el, cardFieldOf(el)]; }).filter(function (p) { return p[1]; });
    var number = null;
    for (var i = 0; i < found.length && !number; i++) if (found[i][1] === "number") number = found[i][0];
    if (!number && foreign(s, CARD_FRAME_RE)) fail(SECRET_ERR.crossCard, { crossOrigin: true });
    if (!number) fail(SECRET_ERR.noCard);
    var scope = scopeOf(number), seen = {}, fields = [];
    found.forEach(function (p) {
      if (seen[p[1]] || !inScope(scope, p[0])) return;
      seen[p[1]] = 1;
      fields.push({ ref: refFor(p[0]), field: p[1], select: tagOf(p[0]) === "select" });
    });
    return { ok: true, origin: originOf(number), fields: fields };
  }

  // A field a saved value may go in: a text field (a password one too) or a list.
  function secretTarget(a, lists) {
    var el = target(a), t = tagOf(el);
    if (!((t === "input" && TEXT_TYPES[inputType(el)]) || t === "textarea" || (lists && t === "select"))) fail(SECRET_ERR.notField);
    if (isDisabled(el)) fail(ERR.disabled);
    if (el.readOnly) fail(ERR.readOnly);
    return el;
  }

  // focusField({ref}): focuses the field, emptied, for Rust to type into as the user would. A list
  // is only focused: fillSecret picks its option.
  function focusField(a) {
    var el = secretTarget(a, true);
    if (!shown(el)) fail(ERR.notVisible);
    var frames = [];
    for (var fe = frameOf(winOf(el)); fe; fe = frameOf(winOf(fe))) frames.unshift(fe);
    frames.forEach(function (f) { try { f.focus(); } catch (e) {} });
    el.focus();
    state.filled.add(el);
    if (tagOf(el) !== "select" && el.value !== "" && !setFieldValue(el, "", "deleteContentBackward", null)) fail(SECRET_ERR.refused);
    return { ok: true };
  }

  // fieldState({ref}): {ok, length}: how much the field holds, never what.
  function fieldState(a) {
    var el = secretTarget(a, true);
    return { ok: true, length: String(el.value).length };
  }

  // The option for a saved month or year: by value or label, as numbers, or a year's last two digits.
  function optionFor(el, want) {
    var w = collapse(want).toLowerCase(), n = /^\d+$/.test(w) ? Number(w) : NaN, opts = el.options, i;
    var choices = [];
    for (i = 0; i < opts.length; i++) if (!opts[i].disabled && opts[i].value !== "") choices.push(opts[i]);
    var keys = function (o) { return [o.value.trim().toLowerCase(), collapse(o.label).toLowerCase()]; };
    for (i = 0; i < choices.length; i++) if (keys(choices[i]).indexOf(w) >= 0) return choices[i];
    if (isNaN(n)) return null;
    for (i = 0; i < choices.length; i++) {
      var k = keys(choices[i]);
      for (var j = 0; j < 2; j++) {
        if (!/^\d+$/.test(k[j])) continue;
        var m = Number(k[j]);
        if (m === n || (n >= 2000 && k[j].length === 2 && m === n % 100)) return choices[i];
      }
    }
    return null;
  }

  // fillSecret({ref, value}): sets the field as typing or picking would. Errors never carry the value.
  function fillSecret(a) {
    var el = secretTarget(a, true), value = a.value == null ? "" : String(a.value);
    try {
      if (tagOf(el) === "select") {
        var opt = optionFor(el, value);
        if (!opt) fail(SECRET_ERR.noOption);
        nativeSetter(el, "value").call(el, opt.value);
        fire(el, "input", "Event", { bubbles: true, composed: true });
      } else {
        if (el.maxLength > 0 && value.length > el.maxLength) fail(SECRET_ERR.tooLong);
        if (!setFieldValue(el, value, "insertReplacementText", null)) fail(SECRET_ERR.refused);
      }
      fire(el, "change", "Event", { bubbles: true });
    } catch (e) {
      if (e instanceof Fail) throw e;
      fail(SECRET_ERR.failed);
    } finally {
      value = "";
    }
    state.filled.add(el);
    return { ok: true };
  }

  // ------------------------------------------------------------------ install
  function entry(fn) {
    return function (a) {
      try {
        touched();
        return fn(a && typeof a === "object" ? a : {});
      } catch (e) {
        if (e instanceof Fail) {
          var res = { ok: false, error: e.message };
          for (var k in e.extra || {}) res[k] = e.extra[k];
          return res;
        }
        return { ok: false, error: ERR.failed + cut(String((e && e.message) || e), 200) };
      }
    };
  }

  var api = {
    version: VERSION,
    snapshot: entry(snapshot),
    find: entry(find),
    locate: entry(locate),
    click: entry(click),
    type: entry(type),
    press: entry(press),
    scroll: entry(scroll),
    select: entry(select),
    check: entry(check),
    focusEditable: entry(focusEditable),
    locateMany: entry(locateMany),
    setChecked: entry(setChecked),
    settled: entry(settled),
    restoreChecks: entry(restoreChecks),
    watch: entry(watch),
    rows: entry(rows),
    changes: entry(changes),
    highlight: entry(highlight),
    highlightDone: entry(highlightDone),
    highlightHide: entry(highlightHide),
    highlightRestore: entry(highlightRestore),
    sweep: entry(sweep),
    flash: entry(flash),
    glow: entry(glow),
    expect: entry(expect),
    screen: entry(screenApi),
    fileTarget: entry(fileTarget),
    fileInputNode: fileInputNode,
    fileState: entry(fileState),
    setFiles: entry(setFiles),
    pickerCheck: entry(pickerCheck),
    loginForm: entry(loginForm),
    codeField: entry(codeField),
    cardForm: entry(cardForm),
    focusField: entry(focusField),
    fieldState: entry(fieldState),
    fillSecret: entry(fillSecret),
  };
  Object.freeze(api);
  try {
    W.addEventListener("scroll", function () { lastScroll = now(); }, { capture: true, passive: true });
  } catch (e) {}
  guardPickers(W);
  try {
    Object.defineProperty(window, NAME, { value: api, configurable: true, enumerable: false, writable: false });
  } catch (e) {}
})();
