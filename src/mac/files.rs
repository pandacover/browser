//! macOS: downloads in tabs (reported as `Event::Download`), the Downloads folder, the folder
//! picker for sharing a folder with the agent, and opening or showing a file through
//! NSWorkspace (never in a tab).
//!
//! wry tells when a download starts (with where it goes) and when it ends (by its address,
//! without the path), so the downloads under way are kept here by tab and address.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::{
    agent::files::DownloadState,
    browser::{self, ArcPicker, Download, Event, TabId},
};

static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(1);

struct Running {
    tab: TabId,
    url: String,
    id: u64,
    path: PathBuf,
    // WKDownload holds its delegate weakly. Wry owns that delegate even after a
    // download-only popup has been removed from the window.
    _popup: Option<super::View>,
}

thread_local! {
    static RUNNING: RefCell<Vec<Running>> = const { RefCell::new(Vec::new()) };
}

/// `~/Downloads`, where WebKit's downloads go here.
pub fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_default()
}

/// wry's download-started handler: let it go where wry chose (`~/Downloads`, with " (n)" for a
/// name in use), and report it.
pub(super) fn download_started(tab: TabId, url: String, path: &Path) -> bool {
    let id = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
    RUNNING.with(|r| r.borrow_mut().push(Running { tab, url, id, path: path.to_path_buf(), _popup: None }));
    browser::post(Event::Download(Download { id, tab, path: path.to_path_buf(), state: DownloadState::InProgress, bytes: 0 }));
    true
}

impl super::View {
    pub fn keep_download_alive(&self, id: u64) {
        RUNNING.with(|running| {
            if let Some(download) = running.borrow_mut().iter_mut().find(|d| d.id == id) {
                download._popup = Some(self.clone());
            }
        });
    }
}

/// wry's download-completed handler (success or not).
pub(super) fn download_completed(tab: TabId, url: String, path: Option<PathBuf>, ok: bool) {
    let found = RUNNING.with(|r| {
        let mut r = r.borrow_mut();
        let i = r.iter().position(|d| d.tab == tab && d.url == url)?;
        Some(r.remove(i))
    });
    let Some(d) = found else { return };
    let path = path.unwrap_or(d.path);
    let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
    let state = if ok { DownloadState::Completed } else { DownloadState::Interrupted("it failed or was cancelled".into()) };
    browser::post(Event::Download(Download { id: d.id, tab, path, state, bytes }));
}

/// The system's folder picker (a modal panel); `Event::FolderPicked` follows (None if the
/// user cancelled).
pub(super) fn pick_folder() {
    browser::post(Event::FolderPicked(pick(true, "Choose a folder the agent can use", "Share folder")));
}

pub(super) fn pick_arc(kind: ArcPicker) {
    browser::post(Event::ArcPicked(kind, pick(kind == ArcPicker::Folder, kind.title(), "Import")));
}

fn pick(folder: bool, title: &str, button: &str) -> Option<PathBuf> {
    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(folder);
    panel.setCanChooseFiles(!folder);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(folder && button == "Share folder");
    panel.setMessage(Some(&NSString::from_str(title)));
    panel.setPrompt(Some(&NSString::from_str(button)));
    if panel.runModal() == NSModalResponseOK {
        panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
    } else {
        None
    }
}

fn file_url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.display().to_string()))
}

/// Open a file with its app.
pub(super) fn open(path: &Path) {
    NSWorkspace::sharedWorkspace().openURL(&file_url(path));
}

/// Show a file selected in the Finder.
pub(super) fn reveal(path: &Path) {
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(path)]));
}
