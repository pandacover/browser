//! Windows: starting at login so routines can run (spec 19), and the notification-area icon
//! a browser started that way shows.
//!
//! - "Start at login, hidden" is a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//!   that starts this exe with `--background`: the window stays hidden until the user opens it.
//! - While hidden there's an icon in the notification area: click to open, right-click for
//!   **Open**, **Pause routines** and **Quit**.

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
        UI::{
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
                SW_SHOW, SetForegroundWindow, ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU,
                WM_LBUTTONUP, WM_RBUTTONUP,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use crate::browser;

/// The notification-area icon's messages to the main window.
pub const WM_APP_TRAY: u32 = WM_APP + 19;
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Browser");
const TRAY_ID: u32 = 19;
const OPEN: usize = 1;
const PAUSE: usize = 2;
const QUIT: usize = 3;

/// The command line the login entry runs.
pub fn login_command(exe: &std::path::Path) -> String {
    format!("\"{}\" {}", exe.display(), crate::agent::routines::BACKGROUND_ARG)
}

/// Turn "Start at login, hidden" on or off (the user's switch in the Routines view).
pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let fail = |e: windows::core::Error| format!("Windows didn't take the change: {}", e.message());
    // SAFETY: the key and value names are static wide strings; the data lives through the call.
    unsafe {
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let data: Vec<u16> = login_command(&exe).encode_utf16().chain(Some(0)).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(data.as_ptr().cast()), (data.len() * 2) as u32).ok().map_err(fail)
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            // Already gone is fine.
            if r.is_ok() || r.0 == 2 { Ok(()) } else { r.ok().map_err(fail) }
        }
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: TRAY_ID, ..Default::default() }
}

/// Show the icon (the browser started hidden).
pub fn add_icon(hwnd: HWND) {
    let mut d = icon_data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_APP_TRAY;
    // SAFETY: a stock icon; the struct is ours and lives through the call.
    unsafe {
        d.hIcon = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
        let tip: Vec<u16> = "Routines run while this is open".encode_utf16().collect();
        d.szTip[..tip.len()].copy_from_slice(&tip);
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

pub fn remove_icon(hwnd: HWND) {
    // SAFETY: the struct is ours and lives through the call.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
    }
}

/// Show the window (from the icon).
pub fn open(hwnd: HWND) {
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// The icon's message: a click opens; a right-click shows its menu.
pub fn on_message(hwnd: HWND, _wparam: WPARAM, lparam: LPARAM) {
    match (lparam.0 & 0xffff) as u32 {
        WM_LBUTTONUP => open(hwnd),
        WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
        _ => {}
    }
}

fn menu(hwnd: HWND) {
    let mut paused = false;
    browser::with_browser(|b| paused = b.routines_paused());
    // SAFETY: a menu we create and destroy here, for our own window.
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, OPEN, &HSTRING::from("Open"));
        let _ = AppendMenuW(m, if paused { MF_STRING | MF_CHECKED } else { MF_STRING }, PAUSE, &HSTRING::from("Pause routines"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, QUIT, &HSTRING::from("Quit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // The menu closes when clicking elsewhere only if our window is in front.
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None).0 as usize;
        let _ = DestroyMenu(m);
        match chosen {
            OPEN => open(hwnd),
            PAUSE => {
                browser::with_browser(|b| b.set_routines_paused(!paused));
            }
            QUIT => {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_entry_starts_this_exe_hidden() {
        let cmd = login_command(std::path::Path::new(r"C:\Program Files\Browser\browser.exe"));
        assert_eq!(cmd, r#""C:\Program Files\Browser\browser.exe" --background"#);
    }
}
