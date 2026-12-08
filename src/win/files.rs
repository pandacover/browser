//! Windows: downloads in tabs (reported as `Event::Download`), the Downloads folder, the
//! folder picker for sharing a folder with the agent, and opening or showing a file through
//! the shell (never in a tab).

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            Shell::{
                FOLDERID_Downloads, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, ILCreateFromPathW, ILFree, KF_FLAG_DEFAULT,
                SHGetKnownFolderPath, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH, ShellExecuteW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w},
};

use crate::{
    agent::files::DownloadState,
    browser::{self, ArcPicker, Download, Event, TabId},
};

/// Ids for downloads, unique for this run.
static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(1);

/// The user's Downloads folder (the known folder, which the user may have moved).
pub fn downloads_dir() -> PathBuf {
    if let Ok(p) = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) } {
        let s = take_pwstr(p);
        if !s.is_empty() {
            return PathBuf::from(s);
        }
    }
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_default()
}

/// Report a tab's downloads: when one starts and when it ends. WebView2 keeps its own download
/// UI; this only watches.
pub(super) unsafe fn register_downloads(id: TabId, view: &ICoreWebView2) -> Result<()> {
    let view4: ICoreWebView2_4 = view.cast()?;
    let mut token = 0i64;
    unsafe {
        view4.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let op = args.DownloadOperation()?;
                let download = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
                let mut path = PWSTR::null();
                let _ = args.ResultFilePath(&mut path);
                let path = PathBuf::from(take_pwstr(path));
                browser::post(Event::Download(Download { id: download, tab: id, path, state: DownloadState::InProgress, bytes: 0 }));
                let mut changed = 0i64;
                op.add_StateChanged(
                    &StateChangedEventHandler::create(Box::new(move |op, _| {
                        if let Some(d) = op.and_then(|op| ended(download, id, &op)) {
                            browser::post(Event::Download(d));
                        }
                        Ok(())
                    })),
                    &mut changed,
                )?;
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// A download that finished or failed (None while it's still going).
fn ended(id: u64, tab: TabId, op: &ICoreWebView2DownloadOperation) -> Option<Download> {
    unsafe {
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
        op.State(&mut state).ok()?;
        let state = if state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
            DownloadState::Completed
        } else if state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
            let _ = op.InterruptReason(&mut reason);
            DownloadState::Interrupted(interrupt_reason(reason.0).into())
        } else {
            return None;
        };
        let mut path = PWSTR::null();
        let _ = op.ResultFilePath(&mut path);
        let mut bytes = 0i64;
        let _ = op.BytesReceived(&mut bytes);
        Some(Download { id, tab, path: PathBuf::from(take_pwstr(path)), state, bytes: bytes.max(0) as u64 })
    }
}

/// Why a download stopped, as people say it (`COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON`).
fn interrupt_reason(reason: i32) -> &'static str {
    match reason {
        26 => "cancelled",
        27 => "the browser closed",
        28 => "paused",
        3 => "the disk is full",
        6 | 8 | 9 => "blocked as unsafe",
        1..=11 => "the file couldn't be saved",
        12..=16 => "a network error",
        20 | 22 => "the site refused it",
        17..=25 => "the site failed",
        _ => "it failed",
    }
}

/// The system's folder picker, as a sheet on the window; `Event::FolderPicked` follows (None
/// if the user cancelled).
pub(super) fn pick_folder(owner: HWND) {
    let picked = unsafe { pick(owner, true, "Choose a folder the agent can use", "Share folder") }.ok().flatten();
    browser::post(Event::FolderPicked(picked));
}

pub(super) fn pick_arc(owner: HWND, kind: ArcPicker) {
    let picked = unsafe { pick(owner, kind == ArcPicker::Folder, kind.title(), "Import") }.ok().flatten();
    browser::post(Event::ArcPicked(kind, picked));
}

unsafe fn pick(owner: HWND, folder: bool, title: &str, button: &str) -> Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        if folder {
            options |= FOS_PICKFOLDERS;
        }
        dialog.SetOptions(options)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        dialog.SetOkButtonLabel(&HSTRING::from(button))?;
        // An error here is the user cancelling.
        if dialog.Show(Some(owner)).is_err() {
            return Ok(None);
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(path.map(PathBuf::from))
    }
}

/// Open a file with its app.
pub(super) fn open(owner: HWND, path: &Path) {
    unsafe {
        ShellExecuteW(Some(owner), w!("open"), &HSTRING::from(path.as_os_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Show a file selected in its folder.
pub(super) fn reveal(path: &Path) {
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
        if !item.is_null() {
            let _ = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_reasons_read_well() {
        assert_eq!(interrupt_reason(26), "cancelled");
        assert_eq!(interrupt_reason(14), "a network error");
        assert_eq!(interrupt_reason(22), "the site refused it");
        assert_eq!(interrupt_reason(3), "the disk is full");
        assert_eq!(interrupt_reason(0), "it failed");
    }
}
