//! Confirming it's the user before a sign-in is allowed beyond one use: Windows Hello
//! (`UserConsentVerifier`, for the browser's window) or Touch ID (`LAContext`, which falls back
//! to the account password). The system's dialog blocks, so it runs on its own thread and the
//! answer comes back as an event; tests pass a fake `Check` and never show a real prompt.

use std::{sync::mpsc, time::Duration};

#[derive(Clone, Debug, PartialEq)]
pub enum Verified {
    Yes,
    /// The user closed the dialog.
    Cancelled,
    /// No Windows Hello or Touch ID (or password) set up on this computer.
    Unavailable,
    /// No answer in time.
    TimedOut,
    Failed(String),
}

/// What the panel calls it.
pub fn name() -> &'static str {
    if cfg!(target_os = "macos") { "Touch ID" } else { "Windows Hello" }
}

/// Asks the system, blocking until the user answers: the reason shown, and the window it's
/// for (Windows; 0 elsewhere).
pub type Check = fn(&str, isize) -> Verified;

/// How long the dialog may stay up before the question goes back to the panel.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Run `check` on its own thread; `done` gets its answer, or `TimedOut` after `timeout`.
pub fn spawn(check: Check, reason: String, window: isize, timeout: Duration, done: impl FnOnce(Verified) + Send + 'static) {
    std::thread::spawn(move || {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(check(&reason, window));
        });
        done(rx.recv_timeout(timeout).unwrap_or(Verified::TimedOut));
    });
}

#[cfg(windows)]
pub fn system(reason: &str, window: isize) -> Verified {
    use windows::{
        Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability},
        Win32::{
            Foundation::HWND,
            System::WinRT::{IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize},
        },
        core::HSTRING,
    };
    use windows_future::IAsyncOperation;

    // This thread is the browser's own (never the UI thread): a multithreaded apartment.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    match UserConsentVerifier::CheckAvailabilityAsync().and_then(|op| op.join()) {
        Ok(a) if a == UserConsentVerifierAvailability::Available => {}
        Ok(_) => return Verified::Unavailable,
        Err(e) => return Verified::Failed(e.message()),
    }
    // A desktop app asks for its window, so the dialog sits over the browser.
    let asked = windows_core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().and_then(|interop| unsafe {
        interop.RequestVerificationForWindowAsync::<IAsyncOperation<UserConsentVerificationResult>>(HWND(window as *mut _), &HSTRING::from(reason))
    });
    match asked.and_then(|op| op.join()) {
        Ok(r) if r == UserConsentVerificationResult::Verified => Verified::Yes,
        Ok(r) if r == UserConsentVerificationResult::Canceled => Verified::Cancelled,
        Ok(r) if r == UserConsentVerificationResult::DeviceNotPresent || r == UserConsentVerificationResult::NotConfiguredForUser || r == UserConsentVerificationResult::DisabledByPolicy => {
            Verified::Unavailable
        }
        Ok(r) => Verified::Failed(format!("Windows Hello said no ({}).", r.0)),
        Err(e) => Verified::Failed(e.message()),
    }
}

#[cfg(target_os = "macos")]
pub fn system(reason: &str, _window: isize) -> Verified {
    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_foundation::NSString;

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    // LAPolicyDeviceOwnerAuthentication: Touch ID, or the account password without it.
    const POLICY: isize = 2;
    // LAError codes for "the user or the system closed it".
    const CANCELLED: [isize; 4] = [-2, -3, -4, -9];
    let Some(class) = AnyClass::get(c"LAContext") else { return Verified::Unavailable };
    let context: Retained<AnyObject> = unsafe { msg_send![class, new] };
    let can: Bool = unsafe { msg_send![&*context, canEvaluatePolicy: POLICY, error: std::ptr::null_mut::<*mut AnyObject>()] };
    if !can.as_bool() {
        return Verified::Unavailable;
    }
    let (tx, rx) = mpsc::channel();
    let reply = RcBlock::new(move |ok: Bool, error: *mut AnyObject| {
        let answer = if ok.as_bool() {
            Verified::Yes
        } else {
            let code: isize = if error.is_null() { 0 } else { unsafe { msg_send![&*error, code] } };
            if CANCELLED.contains(&code) { Verified::Cancelled } else { Verified::Failed(format!("Touch ID said no ({code}).")) }
        };
        let _ = tx.send(answer);
    });
    let text = NSString::from_str(reason);
    let _: () = unsafe { msg_send![&*context, evaluatePolicy: POLICY, localizedReason: &*text, reply: &*reply] };
    rx.recv().unwrap_or(Verified::Failed("Touch ID didn't answer.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(_: &str, _: isize) -> Verified {
        Verified::Yes
    }

    fn cancelled(reason: &str, window: isize) -> Verified {
        assert_eq!((reason, window), ("Let the agent sign in", 42));
        Verified::Cancelled
    }

    fn stuck(_: &str, _: isize) -> Verified {
        std::thread::sleep(Duration::from_secs(5));
        Verified::Yes
    }

    fn answer(check: Check, timeout: Duration) -> Verified {
        let (tx, rx) = mpsc::channel();
        spawn(check, "Let the agent sign in".into(), 42, timeout, move |v| tx.send(v).unwrap());
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn the_answer_comes_back_or_times_out() {
        assert_eq!(answer(yes, TIMEOUT), Verified::Yes);
        assert_eq!(answer(cancelled, TIMEOUT), Verified::Cancelled);
        assert_eq!(answer(stuck, Duration::from_millis(50)), Verified::TimedOut);
    }
}
