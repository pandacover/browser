//! Voice in the browser: the hold-to-talk key and the microphone buttons drive
//! `voice::Dictation`; what it hears goes to the page being dictated into (the agent panel or
//! the command bar) as `{type: "dictation", ...}` messages, and that page sends its field like
//! Enter when the countdown ends. Answers are read aloud when the user turned that on.
//!
//! From the pages: `voice {on}` (the button went down or up), `voiceEdit` (a key or click
//! during the countdown), `voiceEscape`, `voiceSetting {name: "speak"|"autoSend", on}`,
//! `openSettings {page: "microphone"|"speech"}`.
//!
//! Settings live in `voice.json` in the profile: `{speak, autoSend, told}`.

use std::time::Instant;

use serde_json::{Value, json};

use super::{Browser, TimerId};
use crate::{
    session,
    voice::{self, Action, Dictation, Report, SettingsPage, Speaker, Target},
};

/// Ticks the dictation while it listens or counts down (the spec's number, clear of the others).
pub(super) const TIMER_VOICE: TimerId = 23;

/// What the platform's key handling and the recognizers send the browser.
#[derive(Debug)]
pub enum VoiceInput {
    /// The hold-to-talk key (Ctrl+Space, ⌃Space on macOS) went down (true) or up.
    Key(bool),
    /// Esc while the dictation is active (`voice::claims_escape`).
    Escape,
    /// The app lost focus.
    Blur,
    /// A key while an answer is read aloud.
    StopSpeaking,
    /// From the recognizer's thread (`voice::deliver`).
    Report(Report),
}

pub(super) struct VoiceUi {
    dictation: Dictation<voice::Native>,
    speaker: voice::NativeSpeaker,
    speak: bool,
    /// The hold-to-talk key is down (checked on each tick: its key-up can go missing).
    key_held: bool,
    /// What each page was last sent: the panel, the command bar.
    sent: [String; 2],
    /// A one-time "submit" for a page, sent with the next message.
    submit: Option<Target>,
    timer: bool,
}

impl VoiceUi {
    pub fn load() -> VoiceUi {
        let saved: Value = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let mut dictation = Dictation::new(voice::Native::default());
        dictation.auto_send = saved["autoSend"].as_bool().unwrap_or(true);
        dictation.told = saved["told"].as_bool().unwrap_or(false);
        VoiceUi {
            dictation,
            speaker: voice::NativeSpeaker::default(),
            speak: saved["speak"].as_bool().unwrap_or(false),
            key_held: false,
            sent: [String::new(), String::new()],
            submit: None,
            timer: false,
        }
    }

    fn save(&self) {
        let json = json!({ "speak": self.speak, "autoSend": self.dictation.auto_send, "told": self.dictation.told }).to_string();
        let file = path();
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, &file)).is_err() {
            eprintln!("[voice] couldn't save {}", file.display());
        }
    }

    fn stop_speaking(&mut self) {
        if voice::speaking() {
            self.speaker.stop();
            voice::set_speaking(false);
        }
    }
}

fn path() -> std::path::PathBuf {
    session::user_data_dir().join("voice.json")
}

/// The hold-to-talk key as the pages show it.
fn key_label() -> &'static str {
    if cfg!(target_os = "macos") { "⌃Space" } else { "Ctrl+Space" }
}

impl Browser {
    pub(super) fn on_voice_input(&mut self, input: VoiceInput) {
        let now = Instant::now();
        match input {
            VoiceInput::Key(true) => {
                if self.command_open && (self.command_mode.is_split_picker() || self.command_mode.is_dialog()) {
                    return;
                }
                // Auto-repeat is filtered out by the platform, so this is a new press.
                self.voice.stop_speaking();
                self.voice.key_held = true;
                let target = if self.command_open { Target::CommandBar } else { Target::Panel };
                if target == Target::Panel && !self.agent_ready_for_voice() {
                    return;
                }
                self.voice_press(target, now);
            }
            VoiceInput::Key(false) => {
                if std::mem::take(&mut self.voice.key_held) {
                    self.voice.dictation.release(now);
                }
            }
            VoiceInput::Escape => {
                self.voice.stop_speaking();
                self.voice.dictation.escape();
            }
            VoiceInput::Blur => {
                self.voice.key_held = false;
                self.voice.dictation.blur(now);
            }
            VoiceInput::StopSpeaking => self.voice.stop_speaking(),
            VoiceInput::Report(r) => {
                let busy = self.agent.busy();
                let action = self.voice.dictation.report(r, now, busy);
                self.voice_action(action);
            }
        }
        self.ui_dirty = true;
    }

    /// The panel can take dictation (it's open and set up); opens it if needed.
    fn agent_ready_for_voice(&mut self) -> bool {
        let ready = self.agent.ready_for_input();
        if !self.agent.open {
            self.set_agent_open(true);
        }
        ready
    }

    fn voice_press(&mut self, target: Target, now: Instant) {
        let told = self.voice.dictation.told;
        self.voice.dictation.press(target, now);
        if self.voice.dictation.told != told {
            self.voice.save();
        }
    }

    /// A voice message from the panel or the command bar.
    pub(super) fn on_voice_message(&mut self, target: Target, msg: &Value) {
        let now = Instant::now();
        match msg["cmd"].as_str().unwrap_or_default() {
            "voice" if msg["on"].as_bool() == Some(true) => {
                self.voice.stop_speaking();
                if target == Target::Panel && !self.agent_ready_for_voice() {
                    return;
                }
                self.voice_press(target, now);
            }
            "voice" => self.voice.dictation.release(now),
            "voiceEdit" if self.voice.dictation.target() == target => self.voice.dictation.edit(),
            "voiceEscape" if self.voice.dictation.target() == target => {
                self.voice.dictation.escape();
            }
            "voiceSetting" => {
                let on = msg["on"].as_bool().unwrap_or(false);
                match msg["name"].as_str().unwrap_or_default() {
                    "speak" => {
                        self.voice.speak = on;
                        if !on {
                            self.voice.stop_speaking();
                        }
                    }
                    "autoSend" => self.voice.dictation.auto_send = on,
                    _ => return,
                }
                self.voice.save();
                self.voice.sent[0].clear();
            }
            "openSettings" => {
                if let Some(page) = msg["page"].as_str().and_then(SettingsPage::from_name) {
                    voice::open_settings(page);
                }
            }
            _ => {}
        }
        self.ui_dirty = true;
    }

    /// A page (re)loaded: send it its state again.
    pub(super) fn voice_page_ready(&mut self, target: Target) {
        self.voice.sent[usize::from(target == Target::CommandBar)].clear();
        self.ui_dirty = true;
    }

    /// The page being dictated into went away (the command bar closed, the panel closed).
    pub(super) fn voice_gone(&mut self, target: Target) {
        self.voice.dictation.gone(target);
        self.ui_dirty = true;
    }

    pub(super) fn voice_tick(&mut self) {
        let now = Instant::now();
        if self.voice.key_held && self.voice.dictation.listening() && !voice::hotkey_held() {
            self.voice.key_held = false;
            self.voice.dictation.release(now);
        }
        let busy = self.agent.busy();
        let action = self.voice.dictation.tick(now, busy);
        self.voice_action(action);
        self.ui_dirty = true;
    }

    fn voice_action(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Submit(target)) => self.voice.submit = Some(target),
            Some(Action::StopAgent) => self.stop_agent("Stopped."),
            None => {}
        }
    }

    /// Read the agent's answer aloud, if that's on.
    pub(super) fn speak_answer(&mut self, text: &str) {
        if !self.voice.speak {
            return;
        }
        let spoken = voice::speakable(text);
        if !spoken.is_empty() {
            self.voice.speaker.speak(&spoken);
            voice::set_speaking(true);
        }
    }

    /// Send the panel and the command bar their dictation state, if it changed; keep the timer
    /// and the flags the key handling reads up to date.
    pub(super) fn flush_voice(&mut self) {
        let now = Instant::now();
        let v = &mut self.voice;
        voice::set_claims_escape(v.dictation.active());
        let tick = v.dictation.needs_tick();
        if tick != v.timer {
            v.timer = tick;
            if tick {
                self.host.set_timer(TIMER_VOICE, voice::TICK_MS);
            } else {
                self.host.kill_timer(TIMER_VOICE);
            }
        }
        let v = &mut self.voice;
        let submit = v.submit.take();
        for (i, target) in [Target::Panel, Target::CommandBar].into_iter().enumerate() {
            let view = match target {
                Target::Panel if self.agent.ready[0] => self.agent.views[0].clone(),
                Target::CommandBar if self.command_ready => self.command.clone(),
                _ => None,
            };
            let Some(view) = view else { continue };
            let mut state = v.dictation.view(target, now, voice::NOTICE);
            state["key"] = json!(key_label());
            if target == Target::Panel {
                state["settings"] = json!({ "speak": v.speak, "autoSend": v.dictation.auto_send });
            }
            let text = state.to_string();
            if submit == Some(target) {
                state["submit"] = json!(true);
                view.post_json(&state.to_string());
                v.sent[i] = state.to_string();
            } else if text != v.sent[i] {
                view.post_json(&text);
                v.sent[i] = text;
            }
        }
    }
}
