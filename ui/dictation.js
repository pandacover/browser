// Dictation into a text field: the agent panel's composer and the command bar's box.
//
// The microphone is the host's (recorded natively, never through this page). The host sends
// {type:"dictation", state:"idle"|"listening"|"finishing"|"countdown", seq, text, partial,
// keep, sendIn, error:{text, settings}|null, note, notice, key, settings?, submit?}:
// `text` is what this dictation (`seq`) heard for sure and `partial` what it's still hearing.
// Both go after whatever the field held when `seq` started; the partial words show grey until
// they're final. When it's over, `keep` says whether the words stay (false: cancelled, the
// field goes back). `submit` asks the page to send its field, as Enter would.
//
// We send: voice {on} (the button down / up) | voiceEdit (a key or click during the countdown:
// the user takes the field back) | voiceEscape | openSettings {page}.

/* exported dictationField, dictationStatus */

const ACTIVE = ["listening", "finishing", "countdown"];

/** `a` and `b` with one space between them where both have words. */
function joinWords(a, b) {
  a = String(a || "").replace(/\s+$/, "");
  b = String(b || "").trim();
  return a && b ? `${a} ${b}` : a || b;
}

/**
 * Keeps `field` (a textarea or input) in step with the host's dictation messages.
 * `ghost`: an element laid over the field that draws its text, with the partial words grey.
 * `changed()` runs after the field's text changes; `submit()` sends it.
 */
function dictationField({ field, ghost, changed = () => {}, submit = () => {} }) {
  let seq = 0; // the dictation the field is following
  let base = ""; // what the field held when it started
  let done = 0; // dictations that are over for this page (or that the user took back)
  let last = { state: "idle", seq: 0 };

  function show(value, partial) {
    if (field.value !== value) field.value = value;
    const grey = partial.trim();
    field.classList.toggle("ghosted", !!grey);
    ghost.hidden = !grey;
    if (grey) {
      const lead = document.createTextNode(value.slice(0, value.length - grey.length));
      const span = document.createElement("span");
      span.className = "partial";
      span.textContent = grey;
      ghost.replaceChildren(lead, span);
      ghost.scrollTop = field.scrollTop;
      ghost.scrollLeft = field.scrollLeft;
    }
    changed();
  }

  return {
    /** A message from the host. */
    update(m) {
      last = m;
      const active = ACTIVE.includes(m.state);
      if (active && m.seq && m.seq !== seq && m.seq > done) {
        seq = m.seq;
        base = field.value;
      }
      field.readOnly = active && m.seq === seq && m.state !== "countdown";
      if (!m.seq || m.seq !== seq || seq <= done) return;
      const heard = joinWords(base, m.text);
      if (active) {
        show(joinWords(heard, m.state === "countdown" ? "" : m.partial), m.state === "countdown" ? "" : m.partial);
        return;
      }
      done = seq;
      show(m.keep ? heard : base, "");
      if (m.submit && m.keep) submit();
    },
    /** Listening or finishing into this field. */
    get listening() {
      return (last.state === "listening" || last.state === "finishing") && last.seq === seq && seq > done;
    },
    get counting() {
      return last.state === "countdown" && last.seq === seq && seq > done;
    },
    /** The user touched the field during the countdown: it's theirs again. True if it was counting. */
    takeBack() {
      if (!this.counting) return false;
      done = seq;
      last = { ...last, state: "idle" };
      return true;
    },
    /** The page was reset (the command bar closed). */
    reset() {
      seq = 0;
      base = "";
      done = 0;
      last = { state: "idle", seq: 0 };
      field.readOnly = false;
      field.classList.remove("ghosted");
      ghost.hidden = true;
    },
    get last() {
      return last;
    },
  };
}

/** What the status line under the field says: {kind, text, settings, notice}, or null. */
function dictationStatus(m) {
  if (!m) return null;
  if (m.state === "listening") return { kind: "listening", text: "Listening", notice: m.notice };
  if (m.state === "finishing") return { kind: "finishing", text: "Finishing", notice: m.notice };
  if (m.state === "countdown") return { kind: "countdown", text: `Sending in ${m.sendIn} s` };
  if (m.error) return { kind: "error", text: m.error.text, settings: m.error.settings };
  if (m.note) return { kind: "note", text: m.note };
  return null;
}

/** Hold-to-talk on a button: down and up go to the host; a keyboard click is a tap. */
function holdToTalk(button, send) {
  let down = false;
  const release = () => {
    if (!down) return;
    down = false;
    send("voice", { on: false });
  };
  button.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); // keep focus (and the caret) in the field
    down = true;
    try {
      button.setPointerCapture(e.pointerId);
    } catch {}
    send("voice", { on: true });
  });
  button.addEventListener("pointerup", release);
  button.addEventListener("pointercancel", release);
  button.addEventListener("lostpointercapture", release);
  button.addEventListener("mousedown", (e) => e.preventDefault());
  button.addEventListener("click", (e) => {
    // Enter or Space on the focused button: a click, which toggles listening.
    if (e.detail === 0) {
      send("voice", { on: true });
      send("voice", { on: false });
    }
  });
}
