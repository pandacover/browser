//! macOS: starting at login so routines can run (spec 19), through `SMAppService.mainApp`.
//! A login item registered that way gets no arguments, so it opens like any other start;
//! `--background` (given by hand) keeps the window hidden until the Dock icon is clicked.

use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, NSObject},
};
use objc2_foundation::NSError;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// Turn "Start at login" on or off (the user's switch in the Routines view).
pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let Some(class) = AnyClass::get(c"SMAppService") else {
        return Err("Starting at login needs macOS 13 or later.".into());
    };
    // SAFETY: `+[SMAppService mainAppService]` returns the app's own service object, and
    // `register`/`unregister` take only an error out-parameter.
    unsafe {
        let service: Option<Retained<NSObject>> = msg_send![class, mainAppService];
        let Some(service) = service else { return Err("macOS didn't take the change.".into()) };
        let result: Result<(), Retained<NSError>> =
            if on { msg_send![&service, registerAndReturnError: _] } else { msg_send![&service, unregisterAndReturnError: _] };
        result.map_err(|e| format!("macOS didn't take the change: {}", e.localizedDescription()))
    }
}
