//! Windows: system notifications for agent tasks (spec 08). A toast through WinRT, shown under
//! an AppUserModelID registered for the current user (an unpackaged app needs one to show a
//! toast at all); clicking it brings that task forward. If a toast can't be shown, the taskbar
//! button flashes instead.
//!
//! The id is only registered, not set on the process with
//! `SetCurrentProcessExplicitAppUserModelID`: that would change how the taskbar groups and
//! pins the window.

use std::cell::RefCell;

use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier},
    Win32::{
        Foundation::HWND,
        System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW},
        UI::WindowsAndMessaging::{FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx},
    },
    core::{HSTRING, Result, w},
};

use crate::{agent::worker::WorkerEvent, browser};

/// The id toasts are shown under, and the name they show (the product has no name).
const AUMID: &str = "Browser.Agent";
const DISPLAY_NAME: &str = "Browser";
/// Toasts kept alive so their click still arrives.
const KEEP: usize = 8;

thread_local! {
    /// `None` until the first toast; then the notifier, or `Err` if toasts can't be shown.
    static NOTIFIER: RefCell<Option<std::result::Result<ToastNotifier, ()>>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Vec<ToastNotification>> = const { RefCell::new(Vec::new()) };
}

/// Show a notification for task `task`. True if it's a toast (whose click comes back as
/// `WorkerEvent::NotificationClicked`); false if the taskbar button flashed instead.
pub fn notify(hwnd: HWND, title: &str, body: &str, task: u64) -> bool {
    match toast(title, body, task) {
        Ok(()) => true,
        Err(e) => {
            crate::browser::log(&format!("notification: no toast ({e}); flashing the taskbar button"));
            flash(hwnd);
            false
        }
    }
}

fn toast(title: &str, body: &str, task: u64) -> Result<()> {
    let notifier = NOTIFIER.with(|n| {
        n.borrow_mut()
            .get_or_insert_with(|| {
                register();
                ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID)).map_err(|e| {
                    crate::browser::log(&format!("notification: no toast notifier: {e}"));
                })
            })
            .clone()
    });
    let Ok(notifier) = notifier else { return Err(windows::core::Error::empty()) };
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(toast_xml(title, body, task)))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        browser::post_from_worker(WorkerEvent::NotificationClicked(task));
        Ok(())
    }))?;
    notifier.Show(&toast)?;
    SHOWN.with(|s| {
        let mut s = s.borrow_mut();
        s.push(toast);
        if s.len() > KEEP {
            s.remove(0);
        }
    });
    Ok(())
}

/// The toast's XML: a title line and a body, launching with the task's id.
fn toast_xml(title: &str, body: &str, task: u64) -> String {
    format!(
        r#"<toast launch="task={task}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        escape(title),
        escape(body)
    )
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Register the id for the current user (HKCU\Software\Classes\AppUserModelId\<id>), so
/// Windows shows toasts under it with a name. Failing is logged; the toast then fails too.
fn register() {
    let path = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{AUMID}"));
    let mut key = HKEY::default();
    let created = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, &path, None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) };
    if created.is_err() {
        crate::browser::log(&format!("notification: registering the app id failed: {created:?}"));
        return;
    }
    let name: Vec<u8> = DISPLAY_NAME.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    unsafe {
        let _ = RegSetValueExW(key, w!("DisplayName"), None, REG_SZ, Some(&name));
        let _ = RegCloseKey(key);
    }
}

/// Flash the taskbar button until the window comes to the front.
fn flash(hwnd: HWND) {
    let info = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG, uCount: 0, dwTimeout: 0 };
    unsafe {
        let _ = FlashWindowEx(&info);
    }
}

#[cfg(test)]
mod tests {
    use super::toast_xml;

    #[test]
    fn toast_text_is_escaped() {
        let xml = toast_xml("Book <a> table", "Click \"Reserve\" & pay", 7);
        assert!(xml.contains(r#"launch="task=7""#));
        assert!(xml.contains("Book &lt;a&gt; table"));
        assert!(xml.contains("Click &quot;Reserve&quot; &amp; pay"));
    }
}
