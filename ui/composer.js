// The composer's two menus, on any textarea or text input: "/" at the very start for saved
// prompts (and whatever commands the page adds), "@" at the start of a word for mentions of
// tabs, spaces and bookmarks. Used by the agent panel, the command bar and the new tab page.
//
// The page gives us `post(cmd, extra)` to its host. We ask {cmd:"composerItems", kind:
// "prompt"|"mention", query, seq}; the host answers {type:"composerItems", seq, kind, items},
// which the page hands to `receive`. Prompt items: {id, name, text}. Mention items:
// {kind:"tab", id, title, url, favicon, here?} | {kind:"space", id, name, color, tabs} |
// {kind:"bookmark", url, title, favicon} (bookmarks already matched to the query by the host).
// Picking a prompt posts promptUsed {id}.
//
// A mention is "@Its title" in the text, drawn as a chip by a backdrop behind the input. Typing
// inside one makes it plain text; Backspace right after one deletes it whole. `value()` gives
// the text and the mentions still in it, once each: [{kind:"tab", id} | {kind:"space", id} |
// {kind:"bookmark", url, title}]. Nothing in a menu is ever parsed as HTML.
//
// No DOM work happens on load, so the helpers can be tested with node (tests/address.test.js).
(function (root) {
  "use strict";

  const MAX_QUERY = 40;
  const MAX_LABEL = 40;
  const LIMITS = { tab: 8, space: 5, bookmark: 5 };
  const BLANK = /\{[^{}\n]{1,40}\}/g;

  /** The `@` being typed at `caret`: at the start of the text or of a word, with what follows it
   *  on the same line. `taken`: where existing mentions start (they aren't being typed). */
  function mentionAt(text, caret, taken = []) {
    const before = String(text).slice(0, caret);
    const at = before.lastIndexOf("@");
    if (at < 0 || taken.includes(at)) return null;
    if (at > 0 && !/[\s([{"'“‘]/.test(before[at - 1])) return null;
    const query = before.slice(at + 1);
    if (/[\n@]/.test(query) || query.length > MAX_QUERY) return null;
    return { start: at, query };
  }

  /** "/" at the very start of the text, with the caret still on its first line. */
  function promptAt(text, caret) {
    text = String(text);
    if (text[0] !== "/" || caret < 1) return null;
    const query = text.slice(1, caret);
    if (query.includes("\n") || query.length > MAX_QUERY) return null;
    return { start: 0, query };
  }

  /** Where each {blank} is: [[start, end], …]. */
  function blanks(text) {
    return [...String(text).matchAll(BLANK)].map((m) => [m.index, m.index + m[0].length]);
  }

  const norm = (s) => String(s ?? "").normalize("NFC").toLocaleLowerCase();

  /** Every word of `query` appears in one of `fields`. */
  function matches(query, ...fields) {
    const hay = norm(fields.join(" "));
    return norm(query).split(/\s+/).filter(Boolean).every((w) => hay.includes(w));
  }

  /** How a mention reads in the text: one line, at most MAX_LABEL characters. */
  function label(s) {
    const t = String(s ?? "").replace(/\s+/g, " ").trim().replace(/@/g, "");
    return t.length > MAX_LABEL ? `${t.slice(0, MAX_LABEL - 1).trimEnd()}…` : t || "Untitled";
  }

  /** Mentions after an edit from `before` to `after`, the caret ending at `caret`: those
   *  before the change stay, those after it move, those it touched are gone. */
  function shift(mentions, before, after, caret) {
    if (before === after) return mentions;
    const max = Math.min(before.length, after.length);
    let suffix = 0;
    const tailLimit = Math.min(max, after.length - Math.min(caret, after.length));
    while (suffix < tailLimit && before[before.length - 1 - suffix] === after[after.length - 1 - suffix]) suffix++;
    let prefix = 0;
    while (prefix < max - suffix && before[prefix] === after[prefix]) prefix++;
    const oldEnd = before.length - suffix;
    const delta = after.length - before.length;
    const out = [];
    for (const m of mentions) {
      const moved = m.end <= prefix ? m : m.start >= oldEnd ? { ...m, start: m.start + delta, end: m.end + delta } : null;
      if (moved && after.slice(moved.start, moved.end) === "@" + moved.label) out.push(moved);
    }
    return out;
  }

  /** The mentions to send, once each. */
  function refs(mentions) {
    const out = [];
    const keys = new Set();
    for (const m of mentions) {
      const r = m.ref;
      const key = r.kind === "bookmark" ? `b:${r.url}` : `${r.kind}:${r.id}`;
      if (!keys.has(key)) {
        keys.add(key);
        out.push(r);
      }
    }
    return out;
  }

  /** A saved prompt as text to share ("/prompt <name>\n<text>"), and back (also from inside a
   *  ``` fence, with Windows line ends); null if it isn't one. Same format as src/prompts.rs. */
  function promptToText(name, text) {
    return `/prompt ${name}\n${text}`;
  }
  function promptFromText(s) {
    let body = String(s ?? "").replace(/\r\n?/g, "\n").trim();
    if (body.startsWith("```")) {
      const nl = body.indexOf("\n");
      body = nl < 0 ? "" : body.slice(nl + 1).trimEnd();
      if (body.endsWith("```")) body = body.slice(0, -3);
      body = body.trim();
    }
    const nl = body.indexOf("\n");
    const head = nl < 0 ? body : body.slice(0, nl);
    const rest = nl < 0 ? "" : body.slice(nl + 1).trim();
    if (!head.startsWith("/prompt ")) return null;
    const name = head.slice(8).replace(/\s+/g, " ").trim();
    if (!name || !rest) return null;
    return { name, text: rest };
  }

  // ---------------------------------------------------------------- the menus on an input

  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const ICON = {
    tab: '<svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="2.25"/><path d="M2 6.25h12"/></svg>',
    bookmark: '<svg viewBox="0 0 16 16"><path d="M8 2.25l1.7 3.6 3.9.5-2.9 2.7.75 3.9L8 11.05 4.55 12.95l.75-3.9-2.9-2.7 3.9-.5z"/></svg>',
    prompt: '<svg viewBox="0 0 16 16"><path d="M10.5 2.75l-5 10.5"/></svg>',
    command: '<svg viewBox="0 0 16 16"><path d="M2.75 8h10.5M9.75 4.5L13.25 8l-3.5 3.5"/></svg>',
  };

  /**
   * opts: post(cmd, extra); placement "above" | "below"; anchor (element the menu lines up
   * with, default the input); inline (element to show the menu in, in place, instead of
   * floating); gate(kind, text) (may this menu open now?); commands and extras ([{name, label,
   * run}], listed after the prompts); onChange() after the text changes by our hand;
   * onMenu(open) when the menu opens or closes.
   */
  function attach(input, opts = {}) {
    const o = { placement: "above", anchor: null, inline: null, gate: null, commands: [], extras: [], onChange: null, onMenu: null, ...opts };
    const doc = input.ownerDocument;
    let mentions = []; // {start, end, label, ref}
    let last = input.value;
    let composing = false;
    let menu = null; // {kind, start, query, sel, list}
    let seq = 0;
    const items = { prompt: [], mention: [] };
    // The menu opens when "/" or "@" is typed, and stays with that one until it's used, Esc
    // closes it or the caret leaves it: {kind, start}.
    let active = null;
    let blanksOn = false;
    let prompted = false;

    const el = doc.createElement("div");
    el.className = o.inline ? "cmenu inline" : "cmenu";
    el.setAttribute("role", "listbox");
    el.hidden = true;
    (o.inline || doc.body).append(el);

    const backdrop = doc.createElement("div");
    backdrop.className = "cbackdrop";
    backdrop.setAttribute("aria-hidden", "true");
    input.parentNode.classList.add("c-host");
    input.parentNode.insertBefore(backdrop, input);
    input.classList.add("c-over");

    // ------------------------------------------------------------ chips
    const COPY = ["fontFamily", "fontSize", "fontWeight", "fontStyle", "lineHeight", "letterSpacing", "wordSpacing", "textIndent", "textTransform",
      "paddingTop", "paddingRight", "paddingBottom", "paddingLeft", "borderTopWidth", "borderRightWidth", "borderBottomWidth", "borderLeftWidth", "boxSizing", "tabSize"];
    function paint() {
      const cs = getComputedStyle(input);
      const s = backdrop.style;
      for (const k of COPY) s[k] = cs[k];
      s.borderStyle = "solid";
      s.borderColor = "transparent";
      s.whiteSpace = input.localName === "textarea" ? "pre-wrap" : "pre";
      s.left = `${input.offsetLeft}px`;
      s.top = `${input.offsetTop}px`;
      s.width = `${input.offsetWidth}px`;
      s.height = `${input.offsetHeight}px`;
      const text = input.value;
      let html = "";
      let at = 0;
      for (const m of [...mentions].sort((a, b) => a.start - b.start)) {
        html += esc(text.slice(at, m.start)) + `<mark>${esc(text.slice(m.start, m.end))}</mark>`;
        at = m.end;
      }
      html += esc(text.slice(at)) + "​";
      if (backdrop._html !== html) {
        backdrop.innerHTML = html;
        backdrop._html = html;
      }
      backdrop.scrollTop = input.scrollTop;
      backdrop.scrollLeft = input.scrollLeft;
    }

    // ------------------------------------------------------------ the menu
    function list(kind, query) {
      if (kind === "prompt") {
        const out = items.prompt.filter((p) => matches(query, p.name)).map((p) => ({ type: "prompt", label: p.name, sub: String(p.text).split("\n")[0], data: p }));
        for (const c of o.commands) if (matches(query, c.name, c.label)) out.push({ type: "command", label: c.label, sub: `/${c.name}`, data: c });
        for (const c of o.extras) if (matches(query, c.label)) out.push({ type: "command", label: c.label, sub: "", data: c });
        return out;
      }
      const tabs = [];
      const spaces = [];
      const marks = [];
      for (const it of items.mention) {
        if (it.kind === "tab" && tabs.length < LIMITS.tab && matches(query, it.title, it.url, it.here ? "this tab" : "")) {
          const entry = { type: "mention", group: "Tabs", label: it.here ? "This tab" : it.title || it.url, sub: it.here ? it.title : hostOf(it.url), data: it };
          if (it.here) tabs.unshift(entry);
          else tabs.push(entry);
        } else if (it.kind === "space" && spaces.length < LIMITS.space && matches(query, it.name)) {
          spaces.push({ type: "mention", group: "Spaces", label: it.name, sub: it.tabs === 1 ? "1 tab" : `${it.tabs} tabs`, data: it });
        } else if (it.kind === "bookmark" && marks.length < LIMITS.bookmark && matches(query, it.title, it.url)) {
          marks.push({ type: "mention", group: "Bookmarks", label: it.title || it.url, sub: hostOf(it.url), data: it });
        }
      }
      return [...tabs, ...spaces, ...marks];
    }

    function hostOf(url) {
      try {
        return new URL(url).host.replace(/^www\./, "");
      } catch {
        return String(url ?? "");
      }
    }

    function icon(it) {
      if (it.type === "prompt") return ICON.prompt;
      if (it.type === "command") return ICON.command;
      const d = it.data;
      if (d.kind === "space") return `<span class="cdot" style="background:${/^#[0-9a-f]{3,8}$/i.test(d.color || "") ? d.color : "var(--faint)"}"></span>`;
      if (d.favicon && /^(https?:|data:image\/)/.test(d.favicon)) return `<img src="${esc(d.favicon)}" alt="">`;
      return d.kind === "bookmark" ? ICON.bookmark : ICON.tab;
    }

    function render() {
      const open = !!(menu && menu.list.length);
      if (open) {
        let group = null;
        let html = "";
        menu.list.forEach((it, i) => {
          if (it.group && it.group !== group) html += `<div class="cmh">${esc(it.group)}</div>`;
          group = it.group || null;
          html += `<button type="button" class="cmi${i === menu.sel ? " sel" : ""}" role="option" tabindex="-1" data-i="${i}"><span class="ci">${icon(it)}</span><span class="cl">${esc(it.label)}</span><span class="cs">${esc(it.sub)}</span></button>`;
        });
        el.innerHTML = html;
        el.querySelector(".cmi.sel")?.scrollIntoView({ block: "nearest" });
      }
      const was = !el.hidden;
      el.hidden = !open;
      if (open && !o.inline) place();
      if (was !== open) o.onMenu?.(open);
    }

    function place() {
      const r = (o.anchor || input).getBoundingClientRect();
      const view = doc.defaultView;
      el.style.left = `${Math.max(8, r.left)}px`;
      el.style.width = `${Math.max(220, Math.min(r.width, view.innerWidth - 16))}px`;
      if (o.placement === "below") {
        el.style.top = `${r.bottom + 6}px`;
        el.style.bottom = "";
        el.style.maxHeight = `${Math.max(120, view.innerHeight - r.bottom - 14)}px`;
      } else {
        el.style.bottom = `${view.innerHeight - r.top + 6}px`;
        el.style.top = "";
        el.style.maxHeight = `${Math.max(120, r.top - 14)}px`;
      }
    }

    function close() {
      menu = null;
      render();
    }

    /** Open, change or close the menu for what's at the caret now. */
    function update() {
      if (composing) return;
      const text = input.value;
      const caret = input.selectionStart;
      let trig = null;
      if (input.selectionStart === input.selectionEnd) {
        trig = promptAt(text, caret);
        if (trig) trig.kind = "prompt";
        else {
          trig = mentionAt(text, caret, mentions.map((m) => m.start));
          if (trig) trig.kind = "mention";
        }
      }
      if (!trig || !active || trig.kind !== active.kind || trig.start !== active.start || (o.gate && !o.gate(trig.kind, text))) {
        active = null;
        return close();
      }
      const fresh = !menu || menu.kind !== trig.kind || menu.start !== trig.start;
      const changed = fresh || menu.query !== trig.query;
      if (fresh ? true : trig.kind === "mention" && changed) {
        seq++;
        o.post("composerItems", { kind: trig.kind, query: trig.query, seq });
      }
      const l = list(trig.kind, trig.query);
      // A mention query that matches nothing and ends with a space isn't a mention.
      if (!l.length && trig.kind === "mention" && /\s$/.test(trig.query)) return close();
      menu = { ...trig, sel: changed ? 0 : Math.min(menu.sel, Math.max(0, l.length - 1)), list: l };
      render();
    }

    function receive(msg) {
      if (!msg || msg.type !== "composerItems" || msg.seq !== seq || !Array.isArray(msg.items)) return;
      if (msg.kind !== "prompt" && msg.kind !== "mention") return;
      items[msg.kind] = msg.items;
      if (menu && menu.kind === msg.kind) {
        const l = list(menu.kind, menu.query);
        menu.list = l;
        menu.sel = Math.min(menu.sel, Math.max(0, l.length - 1));
        render();
      }
    }

    function changed() {
      paint();
      o.onChange?.();
    }

    function pick(i) {
      const it = menu && menu.list[i];
      if (!it) return;
      const m = menu;
      active = null;
      close();
      if (it.type === "prompt") {
        setText(it.data.text);
        prompted = true;
        o.post("promptUsed", { id: it.data.id });
        blanksOn = nextBlank(0);
        if (!blanksOn) input.setSelectionRange(input.value.length, input.value.length);
        input.focus();
        changed();
        return;
      }
      if (it.type === "command") {
        setText("");
        changed();
        it.data.run();
        return;
      }
      const d = it.data;
      const name = label(d.kind === "space" ? d.name : d.title || d.url);
      const ref = d.kind === "bookmark" ? { kind: "bookmark", url: d.url, title: d.title || "" } : { kind: d.kind, id: d.id };
      const end = input.selectionStart;
      const before = input.value;
      const insert = `@${name} `;
      input.setRangeText(insert, m.start, end, "end");
      mentions = shift(mentions, before, input.value, m.start + insert.length);
      mentions.push({ start: m.start, end: m.start + 1 + name.length, label: name, ref });
      last = input.value;
      input.focus();
      changed();
    }

    /** Select the first {blank} at or after `from` (wrapping round). False if there are none. */
    function nextBlank(from) {
      const b = blanks(input.value);
      if (!b.length) return false;
      const [s, e] = b.find(([s]) => s >= from) || b[0];
      input.setSelectionRange(s, e);
      return true;
    }

    function removeMention(m) {
      const before = input.value;
      input.setRangeText("", m.start, m.end, "end");
      mentions = shift(mentions.filter((x) => x !== m), before, input.value, m.start);
      last = input.value;
      changed();
      update();
    }

    // ------------------------------------------------------------ events
    input.addEventListener("compositionstart", () => {
      composing = true;
      close();
    });
    input.addEventListener("compositionend", () => {
      composing = false;
      onInput(null, true);
    });
    /** `committed`: an IME just committed its text (what it typed counts as typed now). */
    function onInput(e, committed = false) {
      const text = input.value;
      const grew = text.length > last.length || committed;
      mentions = shift(mentions, last, text, input.selectionEnd);
      last = text;
      if (!blanks(text).length) blanksOn = false;
      if (!text.trim()) prompted = false;
      paint();
      if ((e && e.isComposing) || composing) return;
      const c = input.selectionStart;
      if (grew && c > 0 && input.selectionEnd === c) {
        // Just typed: "/" first in the box, or "@" starting a word.
        if (text[c - 1] === "/" && c === 1) active = { kind: "prompt", start: 0 };
        else if (text[c - 1] === "@" && mentionAt(text, c, mentions.map((m) => m.start))) active = { kind: "mention", start: c - 1 };
      }
      update();
    }
    input.addEventListener("input", onInput);
    input.addEventListener("scroll", paint);
    input.addEventListener("click", update);
    input.addEventListener("keyup", (e) => {
      if (/^(Arrow(Left|Right)|Home|End)$/.test(e.key) && !(menu && menu.list.length)) update();
    });
    input.addEventListener("blur", () => setTimeout(() => doc.activeElement !== input && close(), 0));
    input.addEventListener("keydown", (e) => {
      if (e.isComposing || e.keyCode === 229 || composing) {
        // The IME owns these keys (Enter commits the text): nobody else may act on them.
        e.stopImmediatePropagation();
        return;
      }
      const stop = () => {
        e.preventDefault();
        e.stopImmediatePropagation();
      };
      if (menu && menu.list.length) {
        const n = menu.list.length;
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          menu.sel = (menu.sel + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
          render();
          return stop();
        }
        if ((e.key === "Enter" && !e.shiftKey) || (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey)) {
          stop();
          return pick(menu.sel);
        }
        if (e.key === "Escape") {
          active = null;
          close();
          return stop();
        }
        return;
      }
      if (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey && blanksOn) {
        if (nextBlank(input.selectionEnd)) return stop();
        blanksOn = false;
        return;
      }
      if ((e.key === "Backspace" || e.key === "Delete") && !e.ctrlKey && !e.altKey && !e.metaKey && input.selectionStart === input.selectionEnd) {
        const c = input.selectionStart;
        const hit = mentions.find((m) => (e.key === "Backspace" ? m.end === c : m.start === c) || (m.start < c && c < m.end));
        if (hit) {
          stop();
          removeMention(hit);
        }
      }
    });
    el.addEventListener("mousedown", (e) => {
      e.preventDefault(); // keep the focus in the input
      const b = e.target.closest(".cmi");
      if (b) pick(Number(b.dataset.i));
    });
    el.addEventListener("mousemove", (e) => {
      const b = e.target.closest(".cmi");
      if (b && menu && Number(b.dataset.i) !== menu.sel) {
        menu.sel = Number(b.dataset.i);
        render();
      }
    });
    doc.defaultView.addEventListener("resize", () => {
      paint();
      if (menu && !o.inline) place();
    });

    function setText(text) {
      input.value = text;
      mentions = [];
      last = text;
      blanksOn = false;
      prompted = false;
      paint();
    }

    paint();
    return {
      receive,
      close,
      paint,
      setText,
      value: () => ({ text: input.value, mentions: refs(mentions) }),
      clear: () => {
        setText("");
        active = null;
        close();
      },
      isOpen: () => !!(menu && menu.list.length),
      hasMentions: () => mentions.length > 0,
      /** The text came from a saved prompt (and hasn't been cleared since). */
      prompted: () => prompted,
    };
  }

  const api = { attach, mentionAt, promptAt, blanks, matches, label, shift, refs, promptToText, promptFromText };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.Composer = api;
})(typeof window !== "undefined" ? window : globalThis);
