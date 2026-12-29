//! macOS: downloads in tabs (reported as `Event::Download`), the Downloads folder, the folder
//! picker for sharing a folder with the agent, and opening or showing a file through
//! NSWorkspace (never in a tab).
//!
//! Every WKDownload owns its own delegate, including after the opener closes.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, ffi, msg_send,
    rc::Retained, runtime::{NSObject, ProtocolObject},
};
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_foundation::{
    NSArray, NSData, NSError, NSFileManager, NSObjectProtocol, NSSearchPathDirectory,
    NSSearchPathDomainMask, NSString, NSURL, NSURLResponse,
};
use objc2_web_kit::{WKDownload, WKDownloadDelegate};

use super::destinations::Destinations;
use crate::{
    agent::files::DownloadState,
    browser::{self, ArcPicker, Download, Event, TabId},
};

static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static DESTINATIONS: RefCell<Destinations> = RefCell::new(Destinations::default());
}

/// The system's Downloads folder in the current user's domain.
pub fn downloads_dir() -> PathBuf {
    NSFileManager::defaultManager()
        .URLsForDirectory_inDomains(NSSearchPathDirectory::DownloadsDirectory, NSSearchPathDomainMask::UserDomainMask)
        .firstObject().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
        .filter(|path| path.is_absolute())
        .unwrap_or_default()
}

struct Transfer {
    tab: TabId,
    id: u64,
}

impl Transfer {
    fn report(&self, path: PathBuf, state: DownloadState, bytes: u64) {
        browser::post(Event::Download(Download { id: self.id, tab: self.tab, path, state, bytes }));
    }

    fn finish(&self, state: DownloadState) {
        let Some(path) = DESTINATIONS.with_borrow_mut(|paths| paths.release(self.id)) else { return };
        let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        self.report(path, state, bytes);
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Transfer]
    #[name = "BrowserDownloadDelegate"]
    struct DownloadDelegate;

    unsafe impl NSObjectProtocol for DownloadDelegate {}

    unsafe impl WKDownloadDelegate for DownloadDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn destination(
            &self,
            _download: &WKDownload,
            _response: &NSURLResponse,
            suggested: &NSString,
            decide: &block2::DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let transfer = self.ivars();
            let dir = downloads_dir();
            let name = suggested.precomposedStringWithCanonicalMapping().to_string();
            let path = std::fs::create_dir_all(&dir)
                .and_then(|()| DESTINATIONS.with_borrow_mut(|paths| paths.reserve(transfer.id, &dir, &name)));
            let Ok(path) = path else {
                transfer.report(PathBuf::from("Download"), DownloadState::Interrupted("no available download destination".into()), 0);
                decide.call((std::ptr::null_mut(),));
                return;
            };
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), false);
            transfer.report(path, DownloadState::InProgress, 0);
            decide.call((Retained::as_ptr(&url).cast_mut(),));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn finished(&self, _download: &WKDownload) {
            self.ivars().finish(DownloadState::Completed);
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn failed(&self, _download: &WKDownload, _error: &NSError, _resume_data: Option<&NSData>) {
            self.ivars().finish(DownloadState::Interrupted("it failed or was cancelled".into()));
        }
    }
);

impl Drop for DownloadDelegate {
    fn drop(&mut self) {
        // WebKit can discard a cancelled download without another callback.
        let transfer = self.ivars();
        if let Ok(Some(path)) = DESTINATIONS.try_with(|paths| paths.borrow_mut().release(transfer.id)) {
            transfer.report(path, DownloadState::Interrupted("cancelled".into()), 0);
        }
    }
}

/// WKDownload's delegate is weak. Bind it to the native download's lifetime
/// before WebKit asks for the destination. No request URL or tab view needed.
pub(super) fn attach_download(download: &WKDownload, tab: TabId) {
    static KEY: u8 = 0;
    let transfer = Transfer { tab, id: NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed) };
    let delegate = download.mtm().alloc::<DownloadDelegate>().set_ivars(transfer);
    let delegate: Retained<DownloadDelegate> = unsafe { msg_send![super(delegate), init] };
    // Both are live Objective-C objects on the main thread. The private
    // address identifies this association. There is no reference cycle.
    unsafe {
        ffi::objc_setAssociatedObject(
            std::ptr::from_ref(download).cast_mut().cast(),
            std::ptr::from_ref(&KEY).cast(),
            Retained::as_ptr(&delegate).cast_mut().cast(),
            ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
        download.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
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
