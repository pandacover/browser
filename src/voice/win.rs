//! Windows: dictation with SAPI's in-process desktop recognizer ("Microsoft Speech Recognizer
//! 8.0 for Windows", installed with the language's speech pack), which runs on this computer.
//! WinRT's `SpeechRecognizer` isn't used: its dictation grammar is Microsoft's online service.
//!
//! Each session runs on its own thread with its own COM apartment: it opens the default
//! microphone, loads the dictation grammar, and reports hypotheses (`Heard::Partial`) and
//! recognitions (`Heard::Final`) until it's asked to finish or cancel. Answers are read aloud
//! with SAPI's `SpVoice`, also on this computer.

use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, LPARAM},
        Media::Speech::*,
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SPACE},
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};

use super::{Heard, Recognizer, Speaker, VoiceError, deliver};

const RUN: u8 = 0;
const FINISH: u8 = 1;
const CANCEL: u8 = 2;
/// After finishing, how long the engine gets to report the last phrase.
const DRAIN: Duration = Duration::from_millis(1500);
/// `SP_GETWHOLEPHRASE` in sapi.h.
const WHOLE_PHRASE: u32 = u32::MAX;

/// Ctrl and Space both still down (the key-up can be missed when focus moves).
pub fn hotkey_held() -> bool {
    let down = |k: i32| unsafe { GetAsyncKeyState(k) } < 0;
    down(VK_CONTROL.0 as i32) && down(VK_SPACE.0 as i32)
}

/// Where a session's audio comes from.
enum Input {
    Microphone,
    /// A WAV file (tests: recognition without a microphone).
    #[allow(dead_code)]
    File(PathBuf),
}

#[derive(Default)]
pub struct Native {
    flag: Option<Arc<AtomicU8>>,
}

impl Recognizer for Native {
    fn start(&mut self, session: u64) -> Result<(), VoiceError> {
        self.cancel();
        let flag = Arc::new(AtomicU8::new(RUN));
        self.flag = Some(flag.clone());
        std::thread::Builder::new()
            .name("dictation".into())
            .spawn(move || {
                let sink_flag = flag.clone();
                listen(Input::Microphone, &flag, &mut |h| {
                    if sink_flag.load(Ordering::Relaxed) != CANCEL {
                        deliver(session, h);
                    }
                });
            })
            .map_err(|e| VoiceError::Failed(e.to_string()))?;
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(f) = &self.flag {
            let _ = f.compare_exchange(RUN, FINISH, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    fn cancel(&mut self) {
        if let Some(f) = self.flag.take() {
            f.store(CANCEL, Ordering::Relaxed);
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// One session, start to end: reports `Heard::Ended` (or an error) last, unless cancelled.
fn listen(input: Input, flag: &AtomicU8, sink: &mut dyn FnMut(Heard)) {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        match session(&input, flag, sink) {
            Ok(()) => sink(Heard::Ended),
            Err(e) => sink(Heard::Error(e)),
        }
        if com {
            CoUninitialize();
        }
    }
}

fn failed(e: windows::core::Error) -> VoiceError {
    if e.code() == E_ACCESSDENIED {
        VoiceError::PermissionDenied
    } else {
        VoiceError::Failed(e.message().trim().trim_end_matches('.').to_string())
    }
}

/// The default token of a SAPI category (the default recognizer, the default microphone).
unsafe fn default_token(category: PCWSTR) -> windows::core::Result<ISpObjectToken> {
    unsafe {
        let cat: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        cat.SetId(category, false)?;
        let id = cat.GetDefaultTokenId()?;
        let token: ISpObjectToken = CoCreateInstance(&SpObjectToken, None, CLSCTX_ALL)?;
        let set = token.SetId(PCWSTR::null(), PCWSTR(id.0), false);
        CoTaskMemFree(Some(id.0 as *const c_void));
        set?;
        Ok(token)
    }
}

unsafe fn session(input: &Input, flag: &AtomicU8, sink: &mut dyn FnMut(Heard)) -> Result<(), VoiceError> {
    unsafe {
        let rec: ISpRecognizer = CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_ALL).map_err(failed)?;
        let engine = default_token(SPCAT_RECOGNIZERS).map_err(|_| VoiceError::NotInstalled)?;
        rec.SetRecognizer(&engine).map_err(|_| VoiceError::NotInstalled)?;
        match input {
            Input::Microphone => {
                let mic = default_token(SPCAT_AUDIOIN).map_err(|_| VoiceError::NoMicrophone)?;
                rec.SetInput(&mic, true).map_err(|e| if e.code() == E_ACCESSDENIED { VoiceError::PermissionDenied } else { VoiceError::NoMicrophone })?;
            }
            Input::File(path) => {
                let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL).map_err(failed)?;
                stream.BindToFile(&HSTRING::from(path.as_os_str()), SPFM_OPEN_READONLY, None, None, 0).map_err(failed)?;
                rec.SetInput(&stream, true).map_err(failed)?;
            }
        }
        let ctx = rec.CreateRecoContext().map_err(failed)?;
        ctx.SetNotifyWin32Event().map_err(failed)?;
        // `SPFEI()` in sapi.h: the event's bit plus two reserved ones SAPI checks for.
        let bit = |e: SPEVENTENUM| (1u64 << e.0) | (1u64 << SPEI_RESERVED1.0) | (1u64 << SPEI_RESERVED2.0);
        let interest = bit(SPEI_RECOGNITION) | bit(SPEI_HYPOTHESIS) | bit(SPEI_END_SR_STREAM);
        ctx.SetInterest(interest, interest).map_err(failed)?;
        let grammar = ctx.CreateGrammar(0).map_err(failed)?;
        grammar.LoadDictation(PCWSTR::null(), SPLO_STATIC).map_err(|_| VoiceError::NotInstalled)?;
        grammar.SetDictationState(SPRS_ACTIVE).map_err(failed)?;
        rec.SetRecoState(SPRST_ACTIVE).map_err(|e| if e.code() == E_ACCESSDENIED { VoiceError::PermissionDenied } else { failed(e) })?;

        let mut drain_until: Option<Instant> = None;
        loop {
            let _ = ctx.WaitForNotifyEvent(50);
            let mut ended = false;
            loop {
                let mut ev = SPEVENT::default();
                let mut fetched = 0u32;
                if ctx.GetEvents(1, &mut ev, &mut fetched).is_err() || fetched == 0 {
                    break;
                }
                let id = SPEVENTENUM(ev._bitfield & 0xffff);
                let kind = SPEVENTLPARAMTYPE((ev._bitfield >> 16) & 0xffff);
                let text = if (id == SPEI_RECOGNITION || id == SPEI_HYPOTHESIS) && kind == SPET_LPARAM_IS_OBJECT {
                    phrase_text(ev.lParam)
                } else {
                    clear_event(kind, ev.lParam);
                    None
                };
                match (id, text) {
                    (SPEI_RECOGNITION, Some(t)) => sink(Heard::Final(t)),
                    (SPEI_HYPOTHESIS, Some(t)) => sink(Heard::Partial(t)),
                    (SPEI_END_SR_STREAM, _) => ended = true,
                    _ => {}
                }
            }
            match flag.load(Ordering::Relaxed) {
                CANCEL => {
                    let _ = rec.SetRecoState(SPRST_INACTIVE);
                    return Ok(());
                }
                FINISH if drain_until.is_none() => {
                    // Stop taking audio; the engine still reports the phrase it was on.
                    let _ = rec.SetRecoState(SPRST_INACTIVE);
                    drain_until = Some(Instant::now() + DRAIN);
                }
                _ => {}
            }
            if ended || drain_until.is_some_and(|t| Instant::now() >= t) {
                let _ = rec.SetRecoState(SPRST_INACTIVE);
                return Ok(());
            }
        }
    }
}

/// The text of a recognition or hypothesis event's result (and releases it).
unsafe fn phrase_text(lparam: LPARAM) -> Option<String> {
    unsafe {
        let raw = lparam.0 as *mut c_void;
        if raw.is_null() {
            return None;
        }
        // The event holds a reference to the result; this takes it over and releases it.
        let result = ISpRecoResult::from_raw(raw);
        let mut text = PWSTR::null();
        result.GetText(WHOLE_PHRASE, WHOLE_PHRASE, true, &mut text, None).ok()?;
        let s = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const c_void));
        s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// What `SpClearEvent` does for events we don't read.
unsafe fn clear_event(kind: SPEVENTLPARAMTYPE, lparam: LPARAM) {
    unsafe {
        let raw = lparam.0 as *mut c_void;
        if raw.is_null() {
            return;
        }
        if kind == SPET_LPARAM_IS_OBJECT || kind == SPET_LPARAM_IS_TOKEN {
            drop(windows::core::IUnknown::from_raw(raw));
        } else if kind == SPET_LPARAM_IS_POINTER || kind == SPET_LPARAM_IS_STRING {
            CoTaskMemFree(Some(raw as *const c_void));
        }
    }
}

/// Reads answers aloud with SAPI's default voice. Made on first use, on the UI thread (COM is
/// already set up there); speaking is asynchronous.
#[derive(Default)]
pub struct NativeSpeaker {
    voice: Option<ISpVoice>,
}

impl Speaker for NativeSpeaker {
    fn speak(&mut self, text: &str) {
        if self.voice.is_none() {
            self.voice = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) }.map_err(|e| eprintln!("[voice] no voice: {e}")).ok();
        }
        let Some(voice) = &self.voice else { return };
        let flags = (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0) as u32;
        if let Err(e) = unsafe { voice.Speak(&HSTRING::from(text), flags, None) } {
            eprintln!("[voice] couldn't speak: {e}");
        }
    }

    fn stop(&mut self) {
        if let Some(voice) = &self.voice {
            let _ = unsafe { voice.Speak(PCWSTR::null(), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None) };
        }
    }
}

/// Speak `text` into a 16 kHz mono WAV file (for the recognizer test).
#[cfg(test)]
fn synthesize_to_file(text: &str, path: &std::path::Path) -> windows::core::Result<()> {
    use windows::Win32::Media::Audio::{WAVE_FORMAT_PCM, WAVEFORMATEX};
    // SPDFID_WaveFormatEx in sapi.h.
    const WAVE_FORMAT_EX: windows::core::GUID = windows::core::GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
    unsafe {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: 16000,
            nAvgBytesPerSec: 32000,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL)?;
        stream.BindToFile(&HSTRING::from(path.as_os_str()), SPFM_CREATE_ALWAYS, Some(&WAVE_FORMAT_EX), Some(&format), 0)?;
        let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        voice.SetOutput(&stream, true)?;
        voice.Speak(&HSTRING::from(text), SPF_IS_NOT_XML.0 as u32, None)?;
        stream.Close()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real engine, without a microphone: a sentence spoken by SAPI's voice into a WAV
    /// file, then dictated from that file. Needs the speech language pack, so it's ignored by
    /// default: `cargo test sapi_dictation -- --ignored`.
    #[test]
    #[ignore]
    fn sapi_dictation_from_a_file() {
        let dir = std::env::temp_dir().join(format!("voice-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("sentence.wav");
        let said = "Please open my calendar for next week.";
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        synthesize_to_file(said, &wav).expect("synthesize");
        let flag = AtomicU8::new(RUN);
        let mut heard = Vec::new();
        listen(Input::File(wav.clone()), &flag, &mut |h| heard.push(h));
        let _ = std::fs::remove_dir_all(&dir);
        eprintln!("{heard:?}");
        assert_eq!(heard.last(), Some(&Heard::Ended), "{heard:?}");
        let text: Vec<String> = heard.iter().filter_map(|h| if let Heard::Final(t) = h { Some(t.to_lowercase()) } else { None }).collect();
        let text = text.join(" ");
        for word in ["open", "calendar", "week"] {
            assert!(text.contains(word), "{word} in {text:?}");
        }
        assert!(heard.iter().any(|h| matches!(h, Heard::Partial(_))), "hypotheses while it listens");
    }

    /// The real microphone. Never run by default: it turns the microphone on.
    #[test]
    #[ignore]
    fn microphone_dictation_for_five_seconds() {
        let flag = Arc::new(AtomicU8::new(RUN));
        let f = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            f.store(FINISH, Ordering::Relaxed);
        });
        let mut heard = Vec::new();
        listen(Input::Microphone, &flag, &mut |h| {
            eprintln!("{h:?}");
            heard.push(h)
        });
        assert!(matches!(heard.last(), Some(Heard::Ended | Heard::Error(_))));
    }
}
