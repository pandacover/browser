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
    notVisible: "That element is hidden on the page right now. Read the page again.",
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
    badSelector: "That CSS selector isn't valid.",
    noCondition: "Give the text, ref or selector to wait for.",
    badPoint: "Give the pointer's x and y in CSS pixels.",
    noDocument: "The page has no document to draw on.",
    failed: "Something went wrong on the page: ",
  };

  try {
    var had = Object.getOwnPropertyDescriptor(window, NAME);
    if (had && had.value && had.value.version === VERSION) return;
  } catch (e) {}

  var W = window, D = document;
  var MAX_REFS = 5000;
  var state = { seq: 0, byEl: new WeakMap(), byRef: new Map(), passwords: new WeakSet() };
  var pointerUi = null;
  var lastScroll = -1e9; // when the page (or a box in it) last scrolled, for `moving`

  // ------------------------------------------------------------------ small helpers
  function Fail(message, extra) { this.message = message; this.extra = extra; }
  function fail(message, extra) { throw new Fail(message, extra); }
  function cut(s, n) { s = String(s == null ? "" : s); return s.length > n ? s.slice(0, n - 1) + "\u2026" : s; }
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
      if (k.nodeType !== 1 || (pointerUi && k === pointerUi.host)) continue;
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

  function target(a) {
    if (a.ref == null || a.ref === "") fail(ERR.noRef);
    var el = lookup(a.ref);
    if (!el) fail(ERR.gone);
    return el;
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
    if (v !== undefined) d.value = hidesValue(sens) ? (v ? "[hidden]" : "") : cut(v, 300);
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
    if (t === "select") {
      d.options = Array.prototype.slice.call(el.options, 0, 30).map(function (o) {
        var opt = { value: cut(o.value, 80), label: cut(collapse(o.label), 80) };
        if (!hidesValue(sens)) opt.selected = o.selected;
        return opt;
      });
      if (el.options.length > 30) d.optionCount = el.options.length;
    }
    d.inView = inView(el);
    if (sens) d.sensitive = sens;
    var flag = screenLine(name) || (ph && screenLine(ph));
    if (flag) d.flag = flag;
    return d;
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
  // a person can't see goes to `hidden` instead of the text.
  function collect(o) {
    var out = new Out(o.maxChars), hidden = new Out(HIDDEN_MAX), els = [], inks = new Inks();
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
    function visit(el, st) {
      if (pointerUi && el === pointerUi.host) return;
      var t = tagOf(el);
      if (SKIP_TAGS[t] || attr(el, "aria-hidden") === "true") return;
      var cs = styleOf(el), disp = cs.display, r = null;
      if (disp === "none" || cs.contentVisibility === "hidden") return;
      if (disp !== "contents") {
        var rects = el.getClientRects();
        if (!rects.length) return;
        r = el.getBoundingClientRect();
        if ((r.width === 0 || r.height === 0) && /hidden|clip/.test(cs.overflowX + " " + cs.overflowY)) return;
      }
      var vis = cs.visibility === "visible";
      var interactive = disp !== "contents" && isInteractive(el, t, cs);
      if (o.elements && vis && interactive && hasArea(el)) els.push(el);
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
    var root = D.body || D.documentElement;
    if (root) visit(root, TOP);
    return {
      text: out.parts.join(""), truncated: out.full, els: els, ranges: out.ranges, zw: out.zw,
      hidden: o.text ? hidden.parts.join("") : "", smuggled: out.smuggled.concat(hidden.smuggled),
    };
  }

  function scrollInfo() {
    var se = D.scrollingElement || D.documentElement;
    return { y: Math.round(W.scrollY || 0), height: se ? se.scrollHeight : 0, viewport: W.innerHeight };
  }

  function snapshot(a) {
    var maxChars = int(a.maxChars, 12000, 100, 1000000), maxEls = int(a.maxElements, 250, 0, 5000);
    var c = collect({ maxChars: maxChars, text: true, elements: true });
    var els = c.els, extra = {};
    if (els.length > maxEls) {
      // Keep what is on screen first, then the rest in page order.
      var keep = new Set(), i;
      for (i = 0; i < els.length && keep.size < maxEls; i++) if (inView(els[i])) keep.add(els[i]);
      for (i = 0; i < els.length && keep.size < maxEls; i++) keep.add(els[i]);
      extra = { elementsTruncated: true, elementCount: els.length };
      els = els.filter(function (e) { return keep.has(e); });
    }
    var res = { ok: true, url: String(location.href), title: String(D.title || ""), text: c.text, truncated: c.truncated, elements: els.map(describe), scroll: scrollInfo() };
    if (extra.elementsTruncated) { res.elementsTruncated = true; res.elementCount = extra.elementCount; }
    res.flags = screenText(c.text, c).concat(hiddenFlags(c));
    return res;
  }

  function find(a) {
    var q = collapse(a.query);
    if (!q) fail(ERR.emptyQuery);
    var limit = int(a.limit, 20, 1, 100), ql = q.toLowerCase();
    var c = collect({ maxChars: 1000000, text: true, elements: true });
    var text = c.text, lower = text.toLowerCase(), matches = [], total = 0, at = [];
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
      var m = { context: (s > 0 ? "\u2026" : "") + text.slice(s, e).replace(/\s*\n\s*/g, " / ") +(e < text.length ? "\u2026" : "") };
      if (flag) m.flag = flag;
      matches.push(m);
    });
    var elements = [];
    for (var j = 0; j < c.els.length && elements.length < limit; j++) {
      if (accName(c.els[j]).toLowerCase().indexOf(ql) >= 0) elements.push(describe(c.els[j]));
    }
    return { ok: true, query: q, total: total, matches: matches, elements: elements };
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
  function locate(a) {
    var el = target(a);
    if (!shown(el)) fail(ERR.notVisible);
    var wasMoving = moving();
    scrollIntoView(el);
    var p = aim(el), role = roleOf(el), name = accName(el), sens = sensitivity(el, role, name);
    var res = {
      ok: true, x: round(p.x), y: round(p.y), width: round(p.box.width), height: round(p.box.height),
      dpr: W.devicePixelRatio || 1, viewportWidth: W.innerWidth, viewportHeight: W.innerHeight,
    };
    if (sens) res.sensitive = sens;
    res.tag = tagOf(el);
    res.role = role;
    res.name = name;
    res.editable = isEditable(el);
    var hit = hitTest(p.x, p.y);
    var labelled = hit && el.labels && Array.prototype.some.call(el.labels, function (l) { return contains(l, hit); });
    if (hit && !(contains(el, hit) || contains(hit, el) || labelled)) {
      res.obscured = cut(collapse(attr(hit, "aria-label") || textOf(hit)) || tagOf(hit), 80);
    }
    if (wasMoving) res.moving = true;
    return res;
  }

  function click(a) {
    var el = target(a);
    if (isPasswordField(el)) fail(ERR.passwordTouch);
    if (!shown(el)) fail(ERR.notVisible);
    if (isDisabled(el)) fail(ERR.disabled);
    scrollIntoView(el);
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
    var el = editableTarget(target(a));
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
    res.value = hidesValue(sens) ? (v ? "[hidden]" : "") : cut(v == null ? "" : v, 300);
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
      if (!shown(el)) fail(ERR.notVisible);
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
    var res = { ok: true, value: hidesValue(sens) ? "[hidden]" : cut(opt.value, 80), label: hidesValue(sens) ? "[hidden]" : cut(collapse(opt.label), 80) };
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

  function focusEditable() {
    var el = deepActive();
    var res = { ok: true, editable: !!el && el !== el.ownerDocument.body && isEditable(el) };
    if (el) {
      res.tag = tagOf(el);
      var sens = sensitivity(el, roleOf(el), accName(el));
      if (sens) res.sensitive = sens;
    }
    return res;
  }

  // ------------------------------------------------------------------ the agent's pointer
  var HOST_STYLE = [
    ["all", "initial"], ["display", "block"], ["position", "fixed"], ["left", "0"], ["top", "0"], ["width", "0"], ["height", "0"],
    ["margin", "0"], ["padding", "0"], ["border", "0"], ["overflow", "visible"], ["z-index", "2147483647"],
    ["pointer-events", "none"], ["visibility", "visible"], ["opacity", "1"], ["transform", "none"], ["filter", "none"],
  ];
  // The host's own styles are set both inline and as :host !important rules; important rules
  // from inside a shadow root beat the page's, even its inline !important ones.
  var POINTER_CSS = [
    ":host { " + HOST_STYLE.map(function (p) { return p[0] + ": " + p[1] + " !important;"; }).join(" ") + " }",
    ".c { position: absolute; left: 0; top: 0; width: 0; height: 0; opacity: 0; pointer-events: none;",
    "  transition: transform 600ms cubic-bezier(0.2, 0.8, 0.2, 1), opacity 250ms; }",
    ".c.on { opacity: 1; }",
    ".c.still { transition: opacity 250ms; }",
    "svg { position: absolute; z-index: 1; left: -2.2px; top: -2.2px; width: 22px; height: 22px; overflow: visible;",
    "  fill: url(#agent-pointer-gradient); stroke: #fff; stroke-width: 1.5; stroke-linejoin: round;",
    "  filter: drop-shadow(0 1px 1.5px rgba(0, 0, 0, .28)) drop-shadow(0 3px 6px rgba(40, 40, 90, .18));",
    "  transform-origin: 2.2px 2.2px; pointer-events: none; }",
    ".tag { position: absolute; left: 11px; top: 14px; height: 22px; box-sizing: border-box; display: inline-flex; align-items: center;",
    "  padding: 0 9px; border-radius: 4px 11px 11px 11px; background: linear-gradient(120deg, #d9c0fa, #b4bdf6 50%, #a3d8f8);",
    "  color: #0a0a0a; font: 600 12px/1 Inter, \"Segoe UI Variable Text\", \"Segoe UI\", system-ui, sans-serif; letter-spacing: -.005em;",
    "  white-space: nowrap; pointer-events: none;",
    "  box-shadow: 0 0 0 1.5px #fff, 0 2px 4px rgba(0, 0, 0, .12), 0 6px 14px -4px rgba(40, 40, 90, .22); }",
    ".c.flip .tag { left: auto; right: -6px; top: 20px; border-radius: 11px 4px 11px 11px; }",
    ".c.click svg { animation: tap 300ms cubic-bezier(0.2, 0.8, 0.2, 1); }",
    "@keyframes tap { 50% { transform: scale(.82); } }",
    "@media (prefers-reduced-motion: reduce) { .c { transition: opacity 120ms; } .c.click svg { animation: none; } }",
  ].join("\n");

  // Built with DOM calls (no innerHTML, for Trusted Types pages) and styled with a constructed
  // stylesheet (not subject to the page's style-src CSP), in a closed shadow root.
  function pointerOverlay() {
    if (pointerUi && pointerUi.host.isConnected) return pointerUi;
    var de = D.documentElement;
    if (!de) fail(ERR.noDocument);
    var host = D.createElement("div");
    HOST_STYLE.forEach(function (p) { host.style.setProperty(p[0], p[1], "important"); });
    host.setAttribute("aria-hidden", "true");
    var root = host.attachShadow({ mode: "closed" });
    var sheetDone = false;
    try {
      if (W.CSSStyleSheet && "adoptedStyleSheets" in root) {
        var sheet = new W.CSSStyleSheet();
        sheet.replaceSync(POINTER_CSS);
        root.adoptedStyleSheets = [sheet];
        sheetDone = true;
      }
    } catch (e) {}
    if (!sheetDone) { var st = D.createElement("style"); st.textContent = POINTER_CSS; root.appendChild(st); }
    var SVG = "http://www.w3.org/2000/svg";
    var box = D.createElement("div");
    box.className = "c";
    var svg = D.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 20 20");
    var defs = D.createElementNS(SVG, "defs"), grad = D.createElementNS(SVG, "linearGradient");
    grad.setAttribute("id", "agent-pointer-gradient");
    [["x1", "0"], ["y1", "0"], ["x2", "1"], ["y2", "1"]].forEach(function (p) { grad.setAttribute(p[0], p[1]); });
    [["0", "#9a7ef0"], ["1", "#4c9ff0"]].forEach(function (s) {
      var stop = D.createElementNS(SVG, "stop");
      stop.setAttribute("offset", s[0]);
      stop.setAttribute("stop-color", s[1]);
      grad.appendChild(stop);
    });
    defs.appendChild(grad);
    var path = D.createElementNS(SVG, "path");
    path.setAttribute("d", "M2 2 L17.2 8.3 L10.6 10.6 L8.3 17.2 Z");
    svg.appendChild(defs);
    svg.appendChild(path);
    var tag = D.createElement("span");
    tag.className = "tag";
    box.appendChild(svg);
    box.appendChild(tag);
    root.appendChild(box);
    de.appendChild(host);
    pointerUi = { host: host, box: box, tag: tag, timer: 0 };
    return pointerUi;
  }

  function pointer(a) {
    var x = Number(a.x), y = Number(a.y);
    if (a.x == null || a.y == null || !isFinite(x) || !isFinite(y)) fail(ERR.badPoint);
    var ui = pointerOverlay(), box = ui.box;
    var de = D.documentElement;
    if (de.lastElementChild !== ui.host && !box.classList.contains("on")) de.appendChild(ui.host); // stay above later page layers
    ui.tag.textContent = cut(collapse(a.label == null ? "Agent" : a.label), 40) || "Agent";
    var first = !box.classList.contains("on");
    if (first) box.classList.add("still");
    box.style.transform = "translate(" + round(x) + "px, " + round(y) + "px)";
    var flipped = x + 11 + ui.tag.offsetWidth > W.innerWidth - 8;
    box.classList.toggle("flip", flipped);
    if (first) {
      void box.offsetWidth; // place it without animating from the corner
      box.classList.add("on");
      box.classList.remove("still");
    }
    if (a.click) {
      box.classList.remove("click");
      void box.offsetWidth;
      box.classList.add("click");
      clearTimeout(ui.timer);
      ui.timer = setTimeout(function () { box.classList.remove("click"); }, 320);
    }
    return { ok: true, x: round(x), y: round(y), flipped: flipped };
  }

  function pointerHide() {
    if (pointerUi) pointerUi.box.classList.remove("on", "click");
    return { ok: true };
  }

  // ------------------------------------------------------------------ install
  function entry(fn) {
    return function (a) {
      try {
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
    pointer: entry(pointer),
    pointerHide: entry(pointerHide),
    screen: entry(screenApi),
  };
  Object.freeze(api);
  try {
    W.addEventListener("scroll", function () { lastScroll = now(); }, { capture: true, passive: true });
  } catch (e) {}
  try {
    Object.defineProperty(window, NAME, { value: api, configurable: true, enumerable: false, writable: false });
  } catch (e) {}
})();
