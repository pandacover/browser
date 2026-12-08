# 23. Voice

Status: Built, on-device engine only (see "As built") · Phase 5 · Size M · Depends on: none

## Problem

Every request is typed. Long instructions ("go through my unread email from this week, label
the receipts as Finance and the newsletters as Reading, then tell me what needs a reply") are
slow to type and easy to say, and there is no hands-free way to stop or steer the agent.

## What others do

- **Comet** (Perplexity help centre): voice mode on Alt+Shift+V, 36 languages, 10 voices; it
  can open pages, follow links, scroll and switch tabs by voice. Reviewers (MakeUseOf) found it
  "not capable of carrying out complex tasks"; voice runs on GPT Realtime (a third-party
  summary).
- **Aside**: no voice feature found in its docs.

## Goal

- Push-to-talk dictation into the panel composer, the command bar and the new tab page.
- A spoken message runs as a normal task, with every rule unchanged.
- Spoken replies are optional and off by default.
- The user chooses where speech is turned into text, with an on-device option.

## Non-goals

- A wake word or always-listening microphone.
- A separate voice "mode" with different abilities. Voice is an input method; the agent is the
  same agent.
- Voice for approvals of sensitive or consequential actions (see Safety).

## What the user sees

1. A microphone button in the composer (`#composer` in `ui/agent.html`, left of Send), in the
   command bar, and in the new tab page's ask box.
2. **Hold** Ctrl+Space (⌃Space on macOS) or **hold** the button to talk; release to stop. A
   click without holding toggles listening on, and a second click stops. While listening: the
   button pulses, and words appear in the field as they are recognised (grey until final).
3. On release, the text stays in the field for a moment ("Sending in 2 s · Edit") and sends;
   pressing any key or clicking the field cancels the auto-send so the user can edit. A
   setting turns auto-send off.
4. While the agent works, holding the key and saying "stop" stops it (the same as Esc).
   Anything else said is queued as a message, like typing while it works today (`pending`).
5. Spoken replies: model menu → **Read answers aloud** (off by default). When on, the agent's
   final answer (not the steps) is spoken; any key or Esc stops speech.
6. The first use asks for microphone access (the OS prompt) and shows: "Speech is turned into
   text on this computer." or "…by OpenAI." depending on the choice below.

## Design

### Where recognition happens

Two engines, chosen in the model menu under **Voice**: **On this computer** (default) or
**Your provider**.

| | On this computer | Your provider |
|---|---|---|
| Windows | SAPI 5's in-process desktop recognizer (`SpInprocRecognizer` with the dictation grammar, `Win32::Media::Speech` in the `windows` crate). Not WinRT's `Windows.Media.SpeechRecognition.SpeechRecognizer`: its dictation and web-search grammars are Microsoft's online service (they fail with `SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED`, 0x80045509, unless online speech recognition is on), so audio would leave the computer | OpenAI transcription (`POST /v1/audio/transcriptions`, streaming) with the user's OpenAI key or ChatGPT plan, if accepted on that route; not available with an Anthropic key |
| macOS | `SFSpeechRecognizer` with `requiresOnDeviceRecognition = true` (Speech framework, through objc2) | same |
| Privacy | audio stays on the device | audio goes to OpenAI |
| Quality | good for dictation, weaker with names and mixed languages | better |

- On-device first, because the agent's instructions often include personal details.
- If on-device recognition isn't installed for the language (Windows needs the speech language
  pack; macOS may download a model), the panel says so with a link to the OS setting, and
  offers **Use your provider** if one can.
- The ChatGPT plan route must be checked live (`src/agent/live.rs`) before it is offered; the
  plan's rules (store: false, a restricted set of endpoints) may not include transcription. If
  it doesn't, voice with the provider is only for an OpenAI key.

### Audio capture

Native, not in the webview: the panel and command bar are local pages (`browser://ui/`), and
granting microphone access to them through WebView2/WebKit permission prompts would add a web
permission path that sites could confuse with. So:

- The button sends `{cmd: "voice", on: true|false}` to the host.
- Windows: the SAPI recognizer opens the default microphone itself (`SPCAT_AUDIOIN`'s
  default token), on its own thread.
- macOS: `AVAudioEngine` input node feeding `SFSpeechAudioBufferRecognitionRequest`; the
  `NSMicrophoneUsageDescription` and `NSSpeechRecognitionUsageDescription` strings are in
  `macos/Info.plist`, which build.rs embeds in the binary (`__TEXT,__info_plist`) since there
  is no app bundle yet.
- Partial and final text come back as their own message, not in the panel state:
  `{type: "dictation", state, seq, text, partial, keep, sendIn, error, note, notice, key}`
  (plus `settings` for the panel and a one-time `submit`), to the panel or the command bar,
  whichever is being dictated into. `ui/dictation.js` puts them in the field.

New module `src/voice/` (`mod.rs`: the `Dictation` state machine over a `Recognizer` trait,
`win.rs`, `mac.rs`) and the browser's side in `src/browser/voice_run.rs`. The hotkey (hold
Ctrl+Space) is caught by the existing key handling in each platform module (WebView2's
`AcceleratorKeyPressed`, and on macOS the local key monitor, which now also sees key-up and
modifier changes) and only while a browser window is focused.

### Spoken replies

- Windows: SAPI's `SpVoice`, speaking asynchronously (simpler than WinRT's
  `SpeechSynthesizer` → `MediaPlayer`, and also on this computer).
- macOS: `AVSpeechSynthesizer`.
- On device only; text is the final answer with links and Markdown removed.

### Language

The recognition language follows the OS input language, with an override in the Voice menu.
(As built: Windows uses the default speech recognizer chosen in Settings → Time & language →
Speech, macOS the user's language; there is no override yet.)

## Safety

- Push-to-talk only; the microphone is open only while the key or button is held (or toggled
  on), and the button shows it.
- A spoken message is the same as a typed one: every rule in `policy.rs` applies.
- Approvals can't be given by voice. Questions still need Enter, Esc, or a click, so a voice in
  the room (or a video playing) can't approve "Place order". "Stop" by voice is allowed,
  because stopping is always safe.
- With the provider engine, audio is sent only while talking, and the first-use notice says
  where it goes.

## Testing

- Unit: the dictation state machine (hold, release, auto-send countdown, cancel on key, "stop"
  while busy maps to stop and nothing else).
- Headless (`tests/ui.mjs`): fake `dictation` state messages fill the composer, grey partial
  text turns final, auto-send cancels on a key press.
- Manual on each OS: recognition with the on-device engine (can't run in CI: needs a
  microphone and language packs).
- Live: `live_transcribe` sends a short WAV fixture to the provider engine and expects the
  known sentence, only when an OpenAI key is saved.

## As built

- Built: hold-to-talk and click-to-toggle in the panel and the command bar (what's said in the
  command bar asks the agent), live partial text in grey, the 2 s countdown with Edit, Esc and
  keys, "stop" while the agent works, the first-use notice, errors with a link to the system's
  setting (microphone, speech), Read answers aloud, and "Send after speaking" (the auto-send
  setting). Settings are in `voice.json` in the profile.
- Limits: a dictation stops itself at 4,000 characters or after two minutes, and then waits
  for the user instead of sending. A focus change (another app) stops listening without
  sending. Spoken answers are capped at about 1,500 characters, ending at a sentence.
- Not built yet: the **Your provider** engine (it needs a separate raw-audio capture path on
  each OS, and the ChatGPT plan's route must be checked live first), so no audio leaves the
  computer and there's no `live_transcribe`; the new tab page's microphone; the language
  override.
- Tested: the state machine with a fake recognizer (`cargo test voice::`), the pages in
  `tests/ui.mjs` (Chromium and WebKit), and on Windows the real SAPI engine dictating a sentence
  SAPI's voice spoke into a WAV file (`cargo test sapi_dictation -- --ignored`; no microphone).
  The microphone path itself and the macOS backend are manual tests.

## Open questions

- Is Ctrl+Space free enough? It's the input-method switch on some Windows setups (Chinese,
  Japanese keyboards). Fall back to Ctrl+Shift+Space there, or make it configurable.
- Should voice work when the browser isn't focused (a global hotkey)? Not in the first
  version.
- Spoken replies for long answers: read only the first paragraph?
