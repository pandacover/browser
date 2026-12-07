//! macOS: dictation with the Speech framework, on this computer only
//! (`requiresOnDeviceRecognition`), fed from the microphone by `AVAudioEngine`; answers are
//! read aloud with `AVSpeechSynthesizer`. Everything here runs on the main thread except the
//! audio tap and the result handler, which only append audio and `deliver` reports.
//!
//! The first use asks the system for speech recognition permission (and, when the engine
//! starts, for the microphone); the reasons shown are `NSSpeechRecognitionUsageDescription`
//! and `NSMicrophoneUsageDescription` in `macos/Info.plist`, which build.rs embeds in the binary.
//!
//! Not yet run on a Mac: this is compiled (`cargo check --target aarch64-apple-darwin`) but
//! untested.

use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_avf_audio::{
    AVAudioEngine, AVAudioPCMBuffer, AVAudioTime, AVSpeechBoundary, AVSpeechSynthesizer, AVSpeechUtterance,
};
use objc2_foundation::{NSError, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask, SFSpeechRecognizer,
    SFSpeechRecognizerAuthorizationStatus,
};

use super::{Heard, Recognizer, Speaker, VoiceError, deliver};

/// ⌃ still down (the key-up can be missed when focus moves). Space can't be asked about
/// without an event, so only the modifier counts.
pub fn hotkey_held() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Control)
}

/// What the audio tap and the result handler share with the session.
struct Shared {
    session: u64,
    cancelled: AtomicBool,
    /// `stop` was called: an error from here on means "nothing more", not a failure.
    stopping: AtomicBool,
    ended: AtomicBool,
}

impl Shared {
    fn send(&self, heard: Heard) {
        if self.cancelled.load(Ordering::Relaxed) || self.ended.load(Ordering::Relaxed) {
            return;
        }
        if matches!(heard, Heard::Ended | Heard::Error(_)) {
            self.ended.store(true, Ordering::Relaxed);
        }
        deliver(self.session, heard);
    }
}

struct Session {
    shared: Arc<Shared>,
    engine: Retained<AVAudioEngine>,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    // Kept alive for as long as the session (AppKit copies them, but no harm).
    _tap: RcBlock<dyn Fn(NonNull<AVAudioPCMBuffer>, NonNull<AVAudioTime>)>,
    _handler: RcBlock<dyn Fn(*mut SFSpeechRecognitionResult, *mut NSError)>,
}

impl Session {
    /// Stop taking audio.
    fn stop_audio(&self) {
        unsafe {
            self.engine.stop();
            self.engine.inputNode().removeTapOnBus(0);
        }
    }
}

#[derive(Default)]
pub struct Native {
    session: Option<Session>,
}

impl Recognizer for Native {
    fn start(&mut self, session: u64) -> Result<(), VoiceError> {
        self.cancel();
        unsafe {
            match SFSpeechRecognizer::authorizationStatus() {
                SFSpeechRecognizerAuthorizationStatus::Authorized => {}
                SFSpeechRecognizerAuthorizationStatus::NotDetermined => {
                    // The system shows its dialog; the user tries again after answering.
                    SFSpeechRecognizer::requestAuthorization(&RcBlock::new(|_status: SFSpeechRecognizerAuthorizationStatus| {}));
                    return Err(VoiceError::Asking);
                }
                _ => return Err(VoiceError::PermissionDenied),
            }
            let recognizer = SFSpeechRecognizer::new();
            if !recognizer.supportsOnDeviceRecognition() {
                return Err(VoiceError::NotInstalled);
            }
            if !recognizer.isAvailable() {
                return Err(VoiceError::Failed("speech recognition isn't available right now".into()));
            }
            let request = SFSpeechAudioBufferRecognitionRequest::new();
            request.setShouldReportPartialResults(true);
            // Never fall back to Apple's servers.
            request.setRequiresOnDeviceRecognition(true);

            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            let format = input.outputFormatForBus(0);
            if format.channelCount() == 0 || format.sampleRate() <= 0.0 {
                return Err(VoiceError::NoMicrophone);
            }
            let feed = request.clone();
            let tap = RcBlock::new(move |buffer: NonNull<AVAudioPCMBuffer>, _when: NonNull<AVAudioTime>| {
                feed.appendAudioPCMBuffer(buffer.as_ref());
            });
            input.installTapOnBus_bufferSize_format_block(0, 1024, Some(&format), RcBlock::as_ptr(&tap));
            engine.prepare();
            if let Err(e) = engine.startAndReturnError() {
                input.removeTapOnBus(0);
                return Err(VoiceError::Failed(e.localizedDescription().to_string()));
            }

            let shared = Arc::new(Shared { session, cancelled: AtomicBool::new(false), stopping: AtomicBool::new(false), ended: AtomicBool::new(false) });
            let s = shared.clone();
            let handler = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                if let Some(result) = result.as_ref() {
                    // The whole text so far: a partial replaces the last one; the final is all of it.
                    let text = result.bestTranscription().formattedString().to_string();
                    if result.isFinal() {
                        if !text.trim().is_empty() {
                            s.send(Heard::Final(text));
                        }
                        s.send(Heard::Ended);
                    } else {
                        s.send(Heard::Partial(text));
                    }
                } else if let Some(error) = error.as_ref() {
                    // After `stop`, an error just means nothing more was heard ("no speech").
                    if s.stopping.load(Ordering::Relaxed) {
                        s.send(Heard::Ended);
                    } else {
                        s.send(Heard::Error(VoiceError::Failed(error.localizedDescription().to_string())));
                    }
                }
            });
            let task = recognizer.recognitionTaskWithRequest_resultHandler(&request, &handler);
            self.session = Some(Session { shared, engine, request, task, _tap: tap, _handler: handler });
        }
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = &self.session {
            s.shared.stopping.store(true, Ordering::Relaxed);
            s.stop_audio();
            // The task reports what it heard, then `isFinal`.
            unsafe { s.request.endAudio() };
        }
    }

    fn cancel(&mut self) {
        if let Some(s) = self.session.take() {
            s.shared.cancelled.store(true, Ordering::Relaxed);
            s.stop_audio();
            unsafe { s.task.cancel() };
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Reads answers aloud with the system's voice, on this computer.
#[derive(Default)]
pub struct NativeSpeaker {
    synth: Option<Retained<AVSpeechSynthesizer>>,
}

impl Speaker for NativeSpeaker {
    fn speak(&mut self, text: &str) {
        let synth = self.synth.get_or_insert_with(|| unsafe { AVSpeechSynthesizer::new() });
        unsafe {
            synth.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
            synth.speakUtterance(&utterance);
        }
    }

    fn stop(&mut self) {
        if let Some(synth) = &self.synth {
            unsafe { synth.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
        }
    }
}
