//! Voice: push-to-talk dictation into the agent's panel and the command bar, and spoken
//! answers. Speech is turned into text on this computer; no audio leaves it.
//!
//! Hold Ctrl+Space (⌃Space on macOS) or the microphone button to talk and let go to stop; a
//! click (a press shorter than `TAP`) toggles listening on, and the next press stops it. The
//! words go into the field as they are heard. On release the text waits `SEND_DELAY` ("Sending
//! in 2 s · Edit") and then the page sends it like Enter; a key or a click in the field cancels
//! that. While the agent works, saying "stop" stops it (like Esc); anything else is sent, and
//! so queued, like typing while it works. Approvals are never given by voice: the only thing
//! dictation can do to the agent is send a message or stop it.
//!
//! `Dictation` is the whole state machine, written against the `Recognizer` trait so it runs
//! in tests without a microphone. The real recognizers report from their own threads through
//! `deliver`; the browser drains those reports with `drain` on the UI thread.
//!
//! Engines: SAPI's in-process desktop recognizer on Windows (`win.rs`; WinRT's
//! `SpeechRecognizer` dictation is Microsoft's online service, so it isn't used), and
//! `SFSpeechRecognizer` with on-device recognition required on macOS (`mac.rs`).

use std::{
    cell::Cell,
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{Native, NativeSpeaker, hotkey_held};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{Native, NativeSpeaker, hotkey_held};

/// A press shorter than this is a click: it toggles listening on instead of holding.
pub const TAP: Duration = Duration::from_millis(350);
/// How long the heard text waits in the field before it's sent.
pub const SEND_DELAY: Duration = Duration::from_secs(2);
/// Listening stops by itself after this long (a click left on, a key that never came up).
pub const MAX_LISTEN: Duration = Duration::from_secs(120);
/// After the key comes up, how long to wait for the recognizer's last words.
pub const FINISH_WAIT: Duration = Duration::from_secs(4);
/// The most text one dictation adds; listening stops there.
pub const MAX_CHARS: usize = 4000;
/// How often the browser ticks the machine while it's listening or counting down.
pub const TICK_MS: u32 = 100;

/// Where the words go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The agent panel's composer.
    Panel,
    /// The command bar; what's said there asks the agent.
    CommandBar,
}

/// The system settings page that fixes an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Microphone,
    Speech,
}

impl SettingsPage {
    pub fn name(self) -> &'static str {
        match self {
            SettingsPage::Microphone => "microphone",
            SettingsPage::Speech => "speech",
        }
    }

    pub fn from_name(name: &str) -> Option<SettingsPage> {
        match name {
            "microphone" => Some(SettingsPage::Microphone),
            "speech" => Some(SettingsPage::Speech),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceError {
    /// The system won't let the browser use the microphone or speech recognition.
    PermissionDenied,
    /// The system is asking for permission now (macOS's first use): try again after.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Asking,
    NoMicrophone,
    /// No on-device recognizer for the language.
    NotInstalled,
    Failed(String),
}

impl VoiceError {
    pub fn message(&self) -> String {
        let mac = cfg!(target_os = "macos");
        match self {
            VoiceError::PermissionDenied if mac => "The browser isn't allowed to use the microphone or speech recognition.".into(),
            VoiceError::PermissionDenied => "The browser isn't allowed to use the microphone.".into(),
            VoiceError::Asking => "Allow access in the system's dialog, then try again.".into(),
            VoiceError::NoMicrophone => "No microphone found.".into(),
            VoiceError::NotInstalled => "Speech recognition on this computer isn't installed for your language.".into(),
            VoiceError::Failed(why) if why.is_empty() => "Speech recognition stopped working.".into(),
            VoiceError::Failed(why) => format!("Speech recognition stopped working: {why}"),
        }
    }

    pub fn settings(&self) -> Option<SettingsPage> {
        match self {
            VoiceError::PermissionDenied | VoiceError::NoMicrophone => Some(SettingsPage::Microphone),
            VoiceError::NotInstalled => Some(SettingsPage::Speech),
            VoiceError::Asking | VoiceError::Failed(_) => None,
        }
    }
}

/// What a recognizer reports about one session.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// The words being heard now (may still change). Replaces the previous partial.
    Partial(String),
    /// Words it's sure of. Added to what was heard.
    Final(String),
    /// The session is over (after `stop`, or by itself).
    Ended,
    Error(VoiceError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub session: u64,
    pub heard: Heard,
}

/// Turns speech into text. `start` begins a session that reports through `deliver` (or, in
/// tests, straight to the machine); `stop` asks for the last words and then `Heard::Ended`;
/// `cancel` drops the session and reports nothing more.
pub trait Recognizer {
    fn start(&mut self, session: u64) -> Result<(), VoiceError>;
    fn stop(&mut self);
    fn cancel(&mut self);
}

/// Reads answers aloud, on this computer.
pub trait Speaker {
    fn speak(&mut self, text: &str);
    fn stop(&mut self);
}

/// What the browser must do after an input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The page sends its field, as if Enter was pressed.
    Submit(Target),
    /// "Stop" was said while the agent works.
    StopAgent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    /// Down since then: a hold, or a click if it comes up within `TAP`.
    Pressed(Instant),
    /// Clicked on; the next press stops it.
    Toggled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    Listening { hold: Hold, since: Instant },
    /// Stopped listening, waiting for the recognizer's last words. `auto`: send them after.
    Finishing { auto: bool, since: Instant },
    Countdown { until: Instant },
}

pub struct Dictation<R: Recognizer> {
    pub rec: R,
    state: State,
    target: Target,
    /// Numbers each dictation; reports from older ones are ignored, and the pages start a new
    /// field edit when it changes.
    session: u64,
    heard: String,
    partial: String,
    /// The text reached `MAX_CHARS`; more is ignored.
    full: bool,
    /// The heard text stays in the field when it's over (false: cancelled, put the field back).
    keep: bool,
    error: Option<VoiceError>,
    note: Option<&'static str>,
    /// Send after the countdown (a setting, on by default).
    pub auto_send: bool,
    /// The first-use notice was shown (a setting: once per profile).
    pub told: bool,
    notice: bool,
}

/// Said while the agent works, these stop it.
const STOP_WORDS: [&str; 6] = ["stop", "stop it", "stop now", "please stop", "stop please", "stop stop"];

/// Whether `text` is a spoken "stop" (case, punctuation and spacing don't matter).
pub fn is_stop(text: &str) -> bool {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    STOP_WORDS.contains(&words.join(" ").as_str())
}

/// `a` and `b` joined by a space where needed.
fn join(a: &str, b: &str) -> String {
    match (a.trim().is_empty(), b.trim().is_empty()) {
        (true, _) => b.trim().to_string(),
        (_, true) => a.trim_end().to_string(),
        _ => format!("{} {}", a.trim_end(), b.trim()),
    }
}

fn cap(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text.to_string(), false),
    }
}

impl<R: Recognizer> Dictation<R> {
    pub fn new(rec: R) -> Self {
        Dictation {
            rec,
            state: State::Idle,
            target: Target::Panel,
            session: 0,
            heard: String::new(),
            partial: String::new(),
            full: false,
            keep: true,
            error: None,
            note: None,
            auto_send: true,
            told: false,
            notice: false,
        }
    }

    /// Listening, finishing or counting down: Esc belongs to the dictation then.
    pub fn active(&self) -> bool {
        self.state != State::Idle
    }

    pub fn listening(&self) -> bool {
        matches!(self.state, State::Listening { .. })
    }

    /// The browser should call `tick` every `TICK_MS`.
    pub fn needs_tick(&self) -> bool {
        self.active()
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// The key or the button went down.
    pub fn press(&mut self, target: Target, now: Instant) {
        match self.state {
            // A second press while one is held (key repeat, or key and button): nothing.
            State::Listening { hold: Hold::Pressed(_), .. } => {}
            State::Listening { hold: Hold::Toggled, .. } => self.finish(true, now),
            // Still waiting for the last words: wait.
            State::Finishing { .. } => {}
            State::Countdown { .. } | State::Idle => {
                // Talking again during the countdown adds to the text instead of sending it.
                self.state = State::Idle;
                self.start(target, now);
            }
        }
    }

    fn start(&mut self, target: Target, now: Instant) {
        self.session += 1;
        self.target = target;
        self.heard.clear();
        self.partial.clear();
        self.full = false;
        self.keep = true;
        self.error = None;
        self.note = None;
        self.notice = false;
        match self.rec.start(self.session) {
            Ok(()) => {
                self.state = State::Listening { hold: Hold::Pressed(now), since: now };
                if !self.told {
                    self.told = true;
                    self.notice = true;
                }
            }
            Err(e) => {
                self.error = Some(e);
                self.keep = false;
            }
        }
    }

    /// The key or the button came up.
    pub fn release(&mut self, now: Instant) {
        if let State::Listening { hold: Hold::Pressed(at), since } = self.state {
            if now.duration_since(at) < TAP {
                self.state = State::Listening { hold: Hold::Toggled, since };
            } else {
                self.finish(true, now);
            }
        }
    }

    /// Stop listening and wait for the last words.
    fn finish(&mut self, auto: bool, now: Instant) {
        if let State::Listening { .. } = self.state {
            self.rec.stop();
            self.state = State::Finishing { auto, since: now };
        }
    }

    /// Something the recognizer said. `busy`: the agent is working.
    pub fn report(&mut self, r: Report, now: Instant, busy: bool) -> Option<Action> {
        if r.session != self.session || !matches!(self.state, State::Listening { .. } | State::Finishing { .. }) {
            return None;
        }
        match r.heard {
            Heard::Partial(text) if !self.full => {
                self.partial = text;
                self.check_length(now);
            }
            Heard::Final(text) if !self.full => {
                self.heard = join(&self.heard, &text);
                self.partial.clear();
                self.check_length(now);
            }
            Heard::Partial(_) | Heard::Final(_) => {}
            Heard::Ended => {
                let auto = match self.state {
                    State::Finishing { auto, .. } => auto,
                    // It stopped by itself (silence, a time limit): don't send unasked.
                    _ => false,
                };
                return self.end(auto, now, busy);
            }
            Heard::Error(e) => {
                self.rec.cancel();
                self.heard = join(&self.heard, &self.partial);
                self.partial.clear();
                self.keep = !self.heard.is_empty();
                self.error = Some(e);
                self.state = State::Idle;
            }
        }
        None
    }

    fn check_length(&mut self, now: Instant) {
        let all = join(&self.heard, &self.partial);
        let (text, over) = cap(&all, MAX_CHARS);
        if over {
            self.heard = text;
            self.partial.clear();
            self.full = true;
            self.note = Some("That's as much as one message can take.");
            if matches!(self.state, State::Listening { .. }) {
                self.rec.stop();
            }
            self.state = State::Finishing { auto: false, since: now };
        }
    }

    fn end(&mut self, auto: bool, now: Instant, busy: bool) -> Option<Action> {
        self.heard = join(&self.heard, &self.partial);
        self.partial.clear();
        self.state = State::Idle;
        if self.heard.is_empty() {
            self.keep = false;
            self.note = Some("Didn't catch that.");
            return None;
        }
        if busy && is_stop(&self.heard) {
            self.keep = false;
            return Some(Action::StopAgent);
        }
        if auto && self.auto_send {
            self.state = State::Countdown { until: now + SEND_DELAY };
        }
        None
    }

    /// Esc. Returns whether it was the dictation's: while listening it throws the words away,
    /// during the countdown it keeps them and doesn't send.
    pub fn escape(&mut self) -> bool {
        match self.state {
            State::Idle => false,
            State::Listening { .. } | State::Finishing { .. } => {
                self.rec.cancel();
                self.state = State::Idle;
                self.keep = false;
                true
            }
            State::Countdown { .. } => {
                self.state = State::Idle;
                true
            }
        }
    }

    /// A key or a click in the page during the countdown: the user wants to edit.
    pub fn edit(&mut self) {
        if let State::Countdown { .. } = self.state {
            self.state = State::Idle;
        }
    }

    /// The window lost focus: the key-up may never come, so stop listening, and don't send
    /// anything the user isn't there to see.
    pub fn blur(&mut self, now: Instant) {
        match self.state {
            State::Listening { .. } => self.finish(false, now),
            State::Finishing { .. } => self.state = State::Finishing { auto: false, since: now },
            State::Countdown { .. } => self.state = State::Idle,
            State::Idle => {}
        }
    }

    /// The page it was typing into closed (the command bar): drop it all.
    pub fn gone(&mut self, target: Target) {
        if target == self.target && self.active() {
            if matches!(self.state, State::Listening { .. } | State::Finishing { .. }) {
                self.rec.cancel();
            }
            self.state = State::Idle;
            self.keep = false;
        }
    }

    pub fn tick(&mut self, now: Instant, busy: bool) -> Option<Action> {
        match self.state {
            State::Listening { since, .. } if now.duration_since(since) >= MAX_LISTEN => {
                self.note = Some("Stopped listening after two minutes.");
                self.finish(false, now);
                None
            }
            // The recognizer never said it was done: go with what it heard.
            State::Finishing { auto, since } if now.duration_since(since) >= FINISH_WAIT => {
                self.rec.cancel();
                self.end(auto, now, busy)
            }
            State::Countdown { until } if now >= until => {
                self.state = State::Idle;
                Some(Action::Submit(self.target))
            }
            _ => None,
        }
    }

    /// What `target`'s page shows: `{type: "dictation", state, seq, text, partial, keep,
    /// sendIn (seconds), error, note, notice}`. `text` is what this dictation heard for sure and
    /// `partial` what it's still hearing; the page puts both after what the field held when
    /// `seq` started. A page that isn't the target only gets `state: "idle"`.
    pub fn view(&self, target: Target, now: Instant, notice: &str) -> Value {
        let mine = target == self.target;
        let state = match (mine, self.state) {
            (false, _) | (_, State::Idle) => "idle",
            (_, State::Listening { .. }) => "listening",
            (_, State::Finishing { .. }) => "finishing",
            (_, State::Countdown { .. }) => "countdown",
        };
        let send_in = match self.state {
            // Whole seconds, so the page isn't sent a new state every tick.
            State::Countdown { until } if mine => until.saturating_duration_since(now).as_millis().div_ceil(1000) as u64,
            _ => 0,
        };
        json!({
            "type": "dictation",
            "state": state,
            "seq": if mine { self.session } else { 0 },
            "text": if mine { self.heard.as_str() } else { "" },
            "partial": if mine { self.partial.as_str() } else { "" },
            "keep": self.keep,
            "sendIn": send_in,
            "error": self.error.as_ref().filter(|_| mine).map(|e| json!({ "text": e.message(), "settings": e.settings().map(SettingsPage::name) })),
            "note": self.note.filter(|_| mine),
            "notice": (mine && self.notice).then_some(notice),
        })
    }
}

/// The answer as it should be read aloud: no Markdown, no links or addresses, at most about
/// `MAX_SPOKEN` characters (ending at a sentence where it can).
pub fn speakable(text: &str) -> String {
    const MAX_SPOKEN: usize = 1500;
    let mut out = String::new();
    for line in text.lines() {
        let mut l = line.trim();
        l = l.trim_start_matches('#').trim_start();
        for marker in ["- ", "* ", "• ", "> "] {
            if let Some(rest) = l.strip_prefix(marker) {
                l = rest;
            }
        }
        if l.is_empty() {
            continue;
        }
        let mut s = String::new();
        let mut rest = l;
        // [label](url) reads as its label.
        while let Some(open) = rest.find('[') {
            let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
            let Some(end) = rest[close..].find(')').map(|i| close + i) else { break };
            s.push_str(&rest[..open]);
            s.push_str(&rest[open + 1..close]);
            rest = &rest[end + 1..];
        }
        s.push_str(rest);
        let words: Vec<&str> = s.split_whitespace().filter(|w| !w.contains("://") && !w.starts_with("www.")).collect();
        let s = words.join(" ").replace("**", "").replace('`', "").replace("__", "");
        let s = s.trim();
        if s.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(if out.ends_with(['.', '!', '?', ':']) { " " } else { ". " });
        }
        out.push_str(s);
    }
    let (short, over) = cap(&out, MAX_SPOKEN);
    if !over {
        return out;
    }
    match short.rfind(['.', '!', '?']) {
        Some(i) if i > MAX_SPOKEN / 2 => short[..=i].to_string(),
        _ => short,
    }
}

// ------------------------------------------------------------------ reports from other threads

static REPORTS: Mutex<VecDeque<Report>> = Mutex::new(VecDeque::new());

/// From a recognizer's thread: queue a report and wake the UI thread.
pub fn deliver(session: u64, heard: Heard) {
    if let Ok(mut q) = REPORTS.lock() {
        q.push_back(Report { session, heard });
    }
    crate::platform::wake_any_thread();
}

/// On the UI thread: the reports since the last call.
pub fn drain() -> Vec<Report> {
    REPORTS.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}

thread_local! {
    static CLAIMS_ESCAPE: Cell<bool> = const { Cell::new(false) };
    static SPEAKING: Cell<bool> = const { Cell::new(false) };
}

/// Read by each platform's key handling without borrowing the browser.
pub fn claims_escape() -> bool {
    CLAIMS_ESCAPE.get()
}

pub fn set_claims_escape(on: bool) {
    CLAIMS_ESCAPE.set(on);
}

/// An answer is (or was just) being read aloud: the next key stops it.
pub fn speaking() -> bool {
    SPEAKING.get()
}

pub fn set_speaking(on: bool) {
    SPEAKING.set(on);
}

/// Open the system's settings for the microphone or speech recognition.
pub fn open_settings(page: SettingsPage) {
    #[cfg(windows)]
    let (program, url) = (
        "explorer.exe",
        match page {
            SettingsPage::Microphone => "ms-settings:privacy-microphone",
            SettingsPage::Speech => "ms-settings:speech",
        },
    );
    #[cfg(target_os = "macos")]
    let (program, url) = (
        "open",
        match page {
            SettingsPage::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            SettingsPage::Speech => "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
        },
    );
    if let Err(e) = std::process::Command::new(program).arg(url).spawn() {
        eprintln!("[voice] couldn't open settings: {e}");
    }
}

/// The first-use notice: where speech becomes text.
pub const NOTICE: &str = "Speech is turned into text on this computer.";

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what the machine asked of it; `fail` makes the next start fail.
    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        fail: Option<VoiceError>,
    }

    impl Recognizer for Fake {
        fn start(&mut self, session: u64) -> Result<(), VoiceError> {
            self.calls.push(format!("start {session}"));
            match self.fail.take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        fn stop(&mut self) {
            self.calls.push("stop".into());
        }
        fn cancel(&mut self) {
            self.calls.push("cancel".into());
        }
    }

    struct T {
        d: Dictation<Fake>,
        t0: Instant,
    }

    impl T {
        fn new() -> T {
            T { d: Dictation::new(Fake::default()), t0: Instant::now() }
        }
        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }
        fn heard(&mut self, ms: u64, h: Heard) -> Option<Action> {
            self.heard_busy(ms, h, false)
        }
        fn heard_busy(&mut self, ms: u64, h: Heard, busy: bool) -> Option<Action> {
            let session = self.d.session;
            self.d.report(Report { session, heard: h }, self.at(ms), busy)
        }
        fn view(&self, ms: u64) -> Value {
            self.d.view(self.d.target, self.at(ms), NOTICE)
        }
        fn state(&self, ms: u64) -> String {
            self.view(ms)["state"].as_str().unwrap().to_string()
        }
        fn calls(&self) -> Vec<&str> {
            self.d.rec.calls.iter().map(String::as_str).collect()
        }
    }

    fn partial(s: &str) -> Heard {
        Heard::Partial(s.into())
    }
    fn fin(s: &str) -> Heard {
        Heard::Final(s.into())
    }

    #[test]
    fn hold_talk_release_then_sends_after_the_countdown() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        assert_eq!(t.state(0), "listening");
        t.heard(400, partial("go through"));
        let v = t.view(400);
        assert_eq!((v["text"].as_str(), v["partial"].as_str()), (Some(""), Some("go through")));
        t.heard(900, fin("Go through my unread email."));
        t.heard(1200, partial("then label"));
        t.d.release(t.at(1500));
        assert_eq!(t.state(1500), "finishing");
        assert_eq!(t.calls(), ["start 1", "stop"]);
        t.heard(1600, fin("Then label the receipts."));
        assert_eq!(t.heard(1700, Heard::Ended), None);
        let v = t.view(1700);
        assert_eq!(v["state"], "countdown");
        assert_eq!(v["text"], "Go through my unread email. Then label the receipts.");
        assert_eq!(v["sendIn"], 2);
        assert_eq!(v["keep"], true);
        assert_eq!(t.d.tick(t.at(3000), false), None);
        assert_eq!(t.view(3000)["sendIn"], 1);
        assert_eq!(t.d.tick(t.at(3700), false), Some(Action::Submit(Target::Panel)));
        assert_eq!(t.state(3700), "idle");
        assert!(!t.d.active());
    }

    #[test]
    fn a_click_toggles_listening_on_and_the_next_press_stops_it() {
        let mut t = T::new();
        t.d.press(Target::CommandBar, t.at(0));
        t.d.release(t.at(120));
        assert_eq!(t.state(120), "listening", "a click keeps listening");
        t.heard(2000, partial("weather in Lisbon"));
        t.d.press(Target::CommandBar, t.at(3000));
        assert_eq!(t.state(3000), "finishing");
        // The release after the stopping press does nothing more.
        t.d.release(t.at(3100));
        assert_eq!(t.calls(), ["start 1", "stop"]);
        t.heard(3200, Heard::Ended);
        assert_eq!(t.view(3200)["text"], "weather in Lisbon", "the last partial counts when no final came");
        assert_eq!(t.d.tick(t.at(5200), false), Some(Action::Submit(Target::CommandBar)));
    }

    #[test]
    fn escape_while_listening_throws_the_words_away() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("never mind"));
        assert!(t.d.escape());
        assert_eq!(t.calls(), ["start 1", "cancel"]);
        let v = t.view(600);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool()), (Some("idle"), Some(false)));
        // Anything the recognizer still says about that session is ignored.
        t.heard(700, fin("late words"));
        assert_eq!(t.d.tick(t.at(9000), false), None);
        assert!(!t.d.escape(), "Esc isn't the dictation's when idle");
    }

    #[test]
    fn escape_or_a_key_during_the_countdown_keeps_the_text_unsent() {
        for how in ["escape", "edit"] {
            let mut t = T::new();
            t.d.press(Target::Panel, t.at(0));
            t.heard(500, fin("summarize this page"));
            t.d.release(t.at(1000));
            t.heard(1100, Heard::Ended);
            assert_eq!(t.state(1100), "countdown");
            if how == "escape" {
                assert!(t.d.escape());
            } else {
                t.d.edit();
            }
            let v = t.view(1200);
            assert_eq!((v["state"].as_str(), v["keep"].as_bool(), v["text"].as_str()), (Some("idle"), Some(true), Some("summarize this page")), "{how}");
            assert_eq!(t.d.tick(t.at(5000), false), None, "{how}: nothing sent");
        }
    }

    #[test]
    fn with_auto_send_off_the_text_just_stays() {
        let mut t = T::new();
        t.d.auto_send = false;
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("open my calendar"));
        t.d.release(t.at(800));
        t.heard(900, Heard::Ended);
        let v = t.view(900);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool()), (Some("idle"), Some(true)));
        assert_eq!(t.d.tick(t.at(9000), false), None);
    }

    #[test]
    fn key_released_before_anything_was_heard_still_gets_the_last_words() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.d.release(t.at(600));
        assert_eq!(t.state(600), "finishing");
        t.heard(1500, fin("compare these two"));
        assert_eq!(t.state(1500), "finishing", "still waiting for the end");
        t.heard(1600, Heard::Ended);
        assert_eq!(t.state(1600), "countdown");
    }

    #[test]
    fn no_speech_says_so_and_sends_nothing() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.d.release(t.at(800));
        t.heard(900, Heard::Ended);
        let v = t.view(900);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool(), v["note"].as_str()), (Some("idle"), Some(false), Some("Didn't catch that.")));
        assert_eq!(t.d.tick(t.at(9000), false), None);
    }

    #[test]
    fn permission_denied_or_no_microphone_shows_why_with_the_setting() {
        for (e, settings) in [(VoiceError::PermissionDenied, "microphone"), (VoiceError::NoMicrophone, "microphone"), (VoiceError::NotInstalled, "speech")] {
            let mut t = T::new();
            t.d.rec.fail = Some(e.clone());
            t.d.press(Target::Panel, t.at(0));
            assert!(!t.d.active(), "{e:?}");
            let v = t.view(0);
            assert_eq!(v["error"]["text"].as_str(), Some(e.message().as_str()));
            assert_eq!(v["error"]["settings"], settings);
            assert_eq!(v["notice"], Value::Null, "no notice for a start that failed");
            // The key-up that follows does nothing; a new press tries again.
            t.d.release(t.at(500));
            t.d.press(Target::Panel, t.at(2000));
            assert_eq!(t.state(2000), "listening");
            assert_eq!(t.view(2000)["error"], Value::Null);
        }
    }

    #[test]
    fn a_recognizer_error_mid_utterance_keeps_what_was_heard_and_sends_nothing() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("book a table"));
        t.heard(900, partial("for two"));
        t.heard(1000, Heard::Error(VoiceError::Failed("audio device lost".into())));
        assert_eq!(t.calls(), ["start 1", "cancel"]);
        let v = t.view(1000);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool(), v["text"].as_str()), (Some("idle"), Some(true), Some("book a table for two")));
        assert_eq!(v["error"]["text"], "Speech recognition stopped working: audio device lost");
        t.d.release(t.at(1500));
        assert_eq!(t.d.tick(t.at(9000), false), None);
    }

    #[test]
    fn a_very_long_utterance_stops_at_the_limit_and_waits_for_the_user() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        let long = "word ".repeat(MAX_CHARS / 5 + 50);
        t.heard(500, fin(&long));
        assert_eq!(t.calls(), ["start 1", "stop"]);
        let v = t.view(500);
        assert_eq!(v["state"], "finishing");
        let n = v["text"].as_str().unwrap().chars().count();
        assert!((MAX_CHARS - 1..=MAX_CHARS).contains(&n), "{n}");
        t.heard(600, fin("more"));
        t.d.release(t.at(700));
        t.heard(800, Heard::Ended);
        let v = t.view(800);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool()), (Some("idle"), Some(true)), "not sent by itself");
        assert!(v["text"].as_str().unwrap().chars().count() <= MAX_CHARS);
    }

    #[test]
    fn listening_stops_by_itself_after_the_limit_without_sending() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.d.release(t.at(100)); // toggled on, then forgotten
        t.heard(5000, fin("hello"));
        assert_eq!(t.d.tick(t.at(MAX_LISTEN.as_millis() as u64), false), None);
        assert_eq!(t.state(MAX_LISTEN.as_millis() as u64), "finishing");
        t.heard(MAX_LISTEN.as_millis() as u64 + 100, Heard::Ended);
        assert_eq!(t.state(MAX_LISTEN.as_millis() as u64 + 100), "idle");
    }

    #[test]
    fn a_recognizer_that_never_ends_is_given_up_on() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, partial("open the news"));
        t.d.release(t.at(1000));
        assert_eq!(t.d.tick(t.at(1000 + FINISH_WAIT.as_millis() as u64 - 1), false), None);
        assert_eq!(t.d.tick(t.at(1000 + FINISH_WAIT.as_millis() as u64), false), None);
        assert_eq!(t.calls(), ["start 1", "stop", "cancel"]);
        assert_eq!(t.state(1000 + FINISH_WAIT.as_millis() as u64), "countdown");
    }

    #[test]
    fn losing_focus_while_listening_stops_without_sending() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("find flights"));
        t.d.blur(t.at(800));
        assert_eq!(t.calls(), ["start 1", "stop"]);
        t.heard(900, Heard::Ended);
        let v = t.view(900);
        assert_eq!((v["state"].as_str(), v["keep"].as_bool()), (Some("idle"), Some(true)));
        // The key-up arrives later (or never): nothing changes.
        t.d.release(t.at(1500));
        assert_eq!(t.d.tick(t.at(9000), false), None);
    }

    #[test]
    fn losing_focus_during_the_countdown_cancels_the_send() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("find flights"));
        t.d.release(t.at(800));
        t.heard(900, Heard::Ended);
        t.d.blur(t.at(1000));
        assert_eq!(t.state(1000), "idle");
        assert_eq!(t.d.tick(t.at(9000), false), None);
    }

    #[test]
    fn the_command_bar_closing_drops_its_dictation_but_not_the_panels() {
        let mut t = T::new();
        t.d.press(Target::CommandBar, t.at(0));
        t.d.gone(Target::Panel);
        assert_eq!(t.state(10), "listening");
        t.d.gone(Target::CommandBar);
        assert_eq!(t.calls(), ["start 1", "cancel"]);
        assert_eq!(t.view(20)["keep"], false);
        assert!(!t.d.active());
    }

    #[test]
    fn only_the_target_page_sees_the_words() {
        let mut t = T::new();
        t.d.press(Target::CommandBar, t.at(0));
        t.heard(300, partial("weather"));
        let other = t.d.view(Target::Panel, t.at(300), NOTICE);
        assert_eq!((other["state"].as_str(), other["text"].as_str(), other["partial"].as_str(), other["seq"].as_u64()), (Some("idle"), Some(""), Some(""), Some(0)));
        assert_eq!(t.d.view(Target::CommandBar, t.at(300), NOTICE)["partial"], "weather");
    }

    #[test]
    fn a_second_press_while_finishing_or_a_key_repeat_is_ignored() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.d.press(Target::Panel, t.at(500)); // key repeat
        t.d.press(Target::CommandBar, t.at(600)); // the other place's button while held
        assert_eq!(t.calls(), ["start 1"]);
        t.d.release(t.at(1000));
        t.d.press(Target::Panel, t.at(1100));
        assert_eq!(t.calls(), ["start 1", "stop"]);
        assert_eq!(t.state(1100), "finishing");
        assert_eq!(t.d.target(), Target::Panel);
    }

    #[test]
    fn talking_again_during_the_countdown_adds_instead_of_sending() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("open my inbox"));
        t.d.release(t.at(800));
        t.heard(900, Heard::Ended);
        t.d.press(Target::Panel, t.at(1500));
        let v = t.view(1500);
        assert_eq!((v["state"].as_str(), v["seq"].as_u64(), v["text"].as_str()), (Some("listening"), Some(2), Some("")), "a new dictation, after the old text");
        assert_eq!(t.d.tick(t.at(3000), false), None, "the old countdown is gone");
    }

    #[test]
    fn stop_said_while_the_agent_works_stops_it_and_nothing_else() {
        for said in ["stop", "Stop.", " STOP! ", "stop it", "Please stop."] {
            let mut t = T::new();
            t.d.press(Target::Panel, t.at(0));
            t.heard_busy(500, fin(said), true);
            t.d.release(t.at(800));
            assert_eq!(t.heard_busy(900, Heard::Ended, true), Some(Action::StopAgent), "{said:?}");
            let v = t.view(900);
            assert_eq!((v["state"].as_str(), v["keep"].as_bool()), (Some("idle"), Some(false)), "{said:?}: the word leaves the field");
            assert_eq!(t.d.tick(t.at(9000), true), None, "{said:?}: and isn't sent");
        }
    }

    #[test]
    fn anything_else_said_while_the_agent_works_is_sent_to_queue_like_typing() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard_busy(500, fin("stop at the first result"), true);
        t.d.release(t.at(800));
        assert_eq!(t.heard_busy(900, Heard::Ended, true), None);
        assert_eq!(t.state(900), "countdown");
        assert_eq!(t.d.tick(t.at(2900), true), Some(Action::Submit(Target::Panel)));
    }

    #[test]
    fn stop_when_the_agent_is_idle_is_just_a_message() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.heard(500, fin("stop"));
        t.d.release(t.at(800));
        assert_eq!(t.heard(900, Heard::Ended), None);
        assert_eq!(t.state(900), "countdown");
    }

    #[test]
    fn the_first_use_notice_shows_once() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        assert_eq!(t.view(0)["notice"], NOTICE);
        assert!(t.d.told);
        t.d.release(t.at(1000));
        t.heard(1100, Heard::Ended);
        t.d.press(Target::Panel, t.at(2000));
        assert_eq!(t.view(2000)["notice"], Value::Null);
    }

    #[test]
    fn reports_from_an_older_session_are_ignored() {
        let mut t = T::new();
        t.d.press(Target::Panel, t.at(0));
        t.d.escape();
        t.d.press(Target::Panel, t.at(1000));
        let stale = Report { session: 1, heard: fin("old") };
        assert_eq!(t.d.report(stale, t.at(1100), false), None);
        assert_eq!(t.view(1100)["text"], "");
    }

    #[test]
    fn stop_words() {
        for yes in ["stop", "Stop.", "stop it", "STOP NOW", "please stop", "stop, please"] {
            assert!(is_stop(yes), "{yes}");
        }
        for no in ["", "stop at the first result", "don't stop", "stopwatch", "yes", "allow"] {
            assert!(!is_stop(no), "{no}");
        }
    }

    #[test]
    fn spoken_answers_drop_markdown_and_links() {
        assert_eq!(speakable("Found **two** options:\n- one at [Example](https://example.com)\n- `two`"), "Found two options: one at Example. two");
        assert_eq!(speakable("# Done\nSee https://example.org/a for more."), "Done. See for more.");
        assert_eq!(speakable("\n\n"), "");
        let long = "This is a sentence. ".repeat(200);
        let s = speakable(&long);
        assert!(s.len() <= 1500 && s.ends_with('.'), "{}", s.len());
    }

    #[test]
    fn errors_name_their_fix() {
        assert_eq!(VoiceError::Asking.settings(), None);
        assert_eq!(VoiceError::Failed(String::new()).message(), "Speech recognition stopped working.");
        assert_eq!(SettingsPage::from_name("speech"), Some(SettingsPage::Speech));
        assert_eq!(SettingsPage::from_name("x"), None);
    }
}
