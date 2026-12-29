//! Browser state, the same on every platform: UI webviews written in HTML under `ui/` (the
//! sidebar, a toolbar across the top of each page card, and the command bar that floats over
//! the page), and one webview per tab.
//! Everything native (the window, its panes, timers, the webviews themselves) goes through
//! `platform::Host` and `platform::View`: WebView2 and Win32 on Windows (`src/win`), WebKit and
//! AppKit on macOS (`src/mac`).
//!
//! Layout: the sidebar sits on the left; the active tab is a card to its right.
//! Each lives in its own "pane" (a child window on Windows, a view on macOS), so the sidebar
//! can slide out over the page when it's hidden ("peek"). In split view a second card pane sits
//! right beside the first (a hairline apart), and the right-hand tab's webview is moved into
//! it. Each card pane has its own toolbar webview along its top (back, forward, reload, the
//! omnibox), and the tab's page sits below it. The command bar floats above everything.
//!
//! Tabs belong to spaces; the sidebar shows the current space's pinned tabs, then its
//! "today" tabs. Pinned tabs remember their own page and only unload when closed. Today tabs
//! left unseen for a while (12 hours) are archived: closed, and kept in the library with
//! history and bookmarks (`library.rs`), which the command bar searches.
//!
//! No flicker: the UI webviews never stop rendering. A hidden sidebar is only moved out of
//! sight, a toolbar in full screen is only moved above its card, and a closed command bar is
//! only parked out of sight, so showing them never shows an
//! empty frame. The command bar is revealed only once its page says it has drawn the new content.
//! Panes move together in one batch, and nothing is re-set unless it changed.
//!
//! Threading model: everything runs on the UI thread. Webview callbacks never touch
//! `Browser` directly; they push an [`Event`] onto a queue and wake the event loop, which
//! drains the queue. This avoids re-entrancy problems when a webview call fires another
//! event synchronously.

mod agent_run;
pub(crate) mod appearance;
mod arc_import;
mod files;
pub(crate) mod frame_scene;
mod library_view;
mod context;
mod entry;
mod outside;
mod page_kind;
pub(crate) mod performance;
pub(crate) mod resources;
mod profiles;
mod profiles_run;
mod settings;
mod storage;
mod tab_groups;
mod tools;
mod voice_run;

pub use profiles::{ProfileId, Store, Support};
pub(crate) use arc_import::Picker as ArcPicker;
pub(crate) use profiles::prefer_profile;
pub use voice_run::VoiceInput;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

use agent_run::TaskId;
use profiles::{Opened, Profiles};

use crate::{
    actions::{SPACE_COLORS, pastel_color},
    agent::{files::DownloadState, worker::WorkerEvent},
    library::{Library, Page},
    platform::{self, AGENT_URL, COMMAND_URL, Host, LIBRARY_URL, NEW_TAB_URL, SETTINGS_URL, SIDEBAR_TOGGLE_URL, TOOLBAR_URL, UI_ORIGIN, UI_URL, View},
    session,
    theme::{Palette, Rgb},
    update::{self, Updater},
};

/// Extra Windows non-client hit area, independent of the visual page gutter.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const CARD_MARGIN_DIP: i32 = 0;
/// Page corners and the gutter on edges without a sidebar.
const PAGE_GUTTER_DIP: i32 = 8;
const PAGE_CORNER_RADIUS_DIP: i32 = 10;
/// Hovering this close to the left edge reveals the sidebar without reserving layout space.
const PEEK_EDGE_DIP: i32 = 4;
/// Height of the toolbar across the top of each page card (`#toolbar` in ui/toolbar.css fills it).
const TOOLBAR_HEIGHT_DIP: i32 = 40;
const SIDEBAR_TOGGLE_WIDTH_DIP: i32 = 32;
const SIDEBAR_TOGGLE_HEIGHT_DIP: i32 = 26;
// Window coordinates, shared by the open and closed sidebar. macOS leaves room for the traffic lights.
const SIDEBAR_TOGGLE_LEFT_DIP: i32 = if cfg!(target_os = "macos") { 82 } else { 16 };
/// Space for the window controls and sidebar toggle at the left edge of the toolbar.
const TOOLBAR_FIXED_LEFT_DIP: i32 = if cfg!(target_os = "macos") { 118 } else { 52 };
/// The full-height agent sidebar.
const AGENT_PANEL_DIP: i32 = 372;
const AGENT_MIN_DIP: i32 = 304;
const AGENT_MAX_DIP: i32 = 560;
/// The smallest size a parked agent tab lays out at (`Browser::park_bounds`).
const PARK_MIN_DIP: (i32, i32) = (1280, 800);
const SPLIT_DIVIDER_DIP: i32 = 4;
pub const SPLIT_DIVIDER_HIT_DIP: i32 = 8;
const SPLIT_MIN_PANE_DIP: i32 = 200;
const SPLIT_EVEN_RATIO: u16 = session::SPLIT_RATIO_SCALE / 2;
/// Sidebar width in device-independent pixels; the user can drag its edge.
const SIDEBAR_DEFAULT_DIP: i32 = 256;
const SIDEBAR_MIN_DIP: i32 = 200;
const SIDEBAR_MAX_DIP: i32 = 420;
/// Space to reserve beside a docked sidebar so the page and split cards have room.
const CONTENT_MIN_WIDTH_DIP: i32 = 280;
const TIMER_SUSPEND: TimerId = 1;
/// Watches the left edge and any temporary sidebar peek while the sidebar is undocked.
const TIMER_PEEK: TimerId = 2;
const TIMER_SESSION: TimerId = 3;
/// Shows the command bar even if its page never confirmed it had drawn.
const TIMER_PRESENT: TimerId = 4;
#[cfg(windows)]
const TIMER_PAGE_RESIZE_EDGE: TimerId = 5;
/// Hides the outgoing tab even if the incoming one never confirmed it had drawn.
const TIMER_SWAP: TimerId = 6;
const SWAP_TIMEOUT_MS: u32 = 200;
/// Checks the agent's page calls for timeouts while any are waiting.
const TIMER_AGENT: TimerId = 7;
const TIMER_UPDATE: TimerId = 8;
const TIMER_POINTER: TimerId = 9;
const TIMER_ARC_IMPORT: TimerId = 10;
const TIMER_SPLIT_MENU_DISMISS: TimerId = 11;
const SPLIT_MENU_DISMISS_TICK_MS: u32 = 25;
const SPLIT_MENU_CLICK_GRACE: Duration = Duration::from_millis(100);
const UPDATE_INTERVAL_MS: u32 = 30 * 60 * 1000;
/// Prefix of the message a page sends (through a script we run) once it has drawn a frame.
pub const FRAME_MESSAGE: &str = "__browser_frame_";
/// What the agent's page script posts when the user clicks or types in the page (07). Any page
/// could post it too; all it can do is pause the agent in its own tab.
pub const USER_INPUT_MESSAGE: &str = r#"{"type":"userInput"}"#;
/// What `ui/page-entry.js` posts from a web page starts with this (the rest is JSON).
pub const ENTRY_MESSAGE: &str = "__agent_entry:";
/// The longest such message passed on (selections are cut at 20,000 characters).
pub const MAX_ENTRY_MESSAGE: usize = 256 * 1024;
const PEEK_TICK_MS: u32 = 40;
const PAGE_ZOOM_LEVELS: [f64; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
const SESSION_SAVE_MS: u32 = 2000;
const PRESENT_TIMEOUT_MS: u32 = 250;
const SIDEBAR_SLIDE_DURATION: Duration = Duration::from_millis(180);
/// How long the cursor may stray outside the slid-out sidebar before it slides back.
const PEEK_LINGER: Duration = Duration::from_millis(300);
/// Command bar size, in device-independent pixels (the height follows its content).
const COMMAND_WIDTH_DIP: i32 = 680;
const COMMAND_MIN_WIDTH_DIP: i32 = 200;
const COMMAND_MIN_HEIGHT_DIP: i32 = 58;
/// The command bar's webview is always this tall, so a longer list of results never has to
/// be laid out again while it shows; the window around it just reveals more of it.
const COMMAND_MAX_HEIGHT_DIP: i32 = 520;
const SUSPEND_CHECK_MS: u32 = 15_000;
/// Background tabs idle this long are frozen (WebView2's `TrySuspend`; override with
/// the `BROWSER_SUSPEND_SECS` environment variable).
const DEFAULT_SUSPEND_AFTER: Duration = Duration::from_secs(5 * 60);
const MAX_CLOSED_TABS: usize = 25;
/// Today tabs not seen for this long are archived (override with `BROWSER_ARCHIVE_SECS`).
const DEFAULT_ARCHIVE_AFTER_SECS: u64 = 12 * 60 * 60;
/// History changes with every page, so it's written at most this often (and on exit).
const LIBRARY_SAVE_EVERY: Duration = Duration::from_secs(10);
/// History and bookmark results in the command bar (a few extra, since the bar drops any
/// that are already open as tabs).
const COMMAND_SUGGESTIONS: usize = 10;
const ARCHIVE_RESULTS: usize = 40;
const MAX_SPACE_NAME: usize = 40;
/// How long the Archive button says how many tabs it just took.
const ARCHIVED_FLASH: Duration = Duration::from_secs(6);
const WHITE: Rgb = (255, 255, 255);
/// Reads the page's background color, so the frame or two before a resized page is drawn
/// again is filled with a matching color instead of a contrasting strip.
/// Many sites paint their background on a full-size element rather than <body>, so this looks
/// at what's behind the right edge first (where a growing page opens up), skipping small things.
const BACKGROUND_SCRIPT: &str = r#"(() => {
  const solid = (c) => /^rgb\(/.test(c) || /^rgba\(.*,\s*1\)$/.test(c);
  const behind = (e, minHeight) => {
    for (; e && e.nodeType === 1; e = e.parentElement) {
      const c = getComputedStyle(e).backgroundColor;
      if (solid(c) && e.getBoundingClientRect().height >= minHeight) return c;
    }
    return "";
  };
  const edge = document.elementFromPoint(Math.max(0, innerWidth - 4), innerHeight / 2);
  return behind(edge, innerHeight / 2) || behind(document.body, 0) || behind(document.documentElement, 0) ||
    (matchMedia("(prefers-color-scheme: dark)").matches &&
      /dark/.test(getComputedStyle(document.documentElement).colorScheme) ? "rgb(18, 18, 18)" : "rgb(255, 255, 255)");
})()"#;

pub type TabId = u32;

thread_local! {
    static NEXT_TAB_ID: Cell<TabId> = const { Cell::new(1) };
    static NEXT_TAB_VIEW: Cell<u64> = const { Cell::new(1) };
}

pub(crate) fn next_tab_id() -> TabId {
    NEXT_TAB_ID.with(|id| id.replace(id.get() + 1))
}

/// Identifies one native view, even when its tab moves to another profile or is restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabViewId {
    pub tab: TabId,
    serial: u64,
}

impl TabViewId {
    pub fn new(tab: TabId) -> Self {
        Self { tab, serial: NEXT_TAB_VIEW.with(|id| id.replace(id.get() + 1)) }
    }

    pub fn event(self, event: Event) -> Event {
        Event::FromTabView(self, Box::new(event))
    }

    pub fn post(self, event: Event) {
        post(self.event(event));
    }
}
type SpaceId = u32;
pub type TimerId = usize;

/// A rectangle in physical pixels (Windows) or points (macOS), relative to the window's
/// client area unless said otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

pub struct ChromeLayout {
    pub sidebar: Rect,
    pub toggle: Rect,
    pub agent: Rect,
    pub page_corners: [Rect; 4],
    pub corner_pixels: [Vec<u8>; 4],
    pub color: Rgb,
}

/// Round only the outside edges. A split preview can put the second native pane on the left.
fn page_corners([a, b]: [Rect; 2], toolbar: i32, radius: i32) -> [Rect; 4] {
    let (leftmost, rightmost) = if b.width() <= 0 {
        (a, a)
    } else if a.width() <= 0 {
        (b, b)
    } else if a.left < b.left {
        (a, b)
    } else {
        (b, a)
    };
    std::array::from_fn(|index| {
        let card = if index & 1 == 0 { leftmost } else { rightmost };
        if radius == 0 || card.width() < 2 * radius || card.height() < toolbar + 2 * radius {
            return Rect::default();
        }
        let left = if index & 1 == 0 { card.left } else { card.right - radius };
        let top = if index & 2 == 0 { card.top + toolbar } else { card.bottom - radius };
        Rect { left, top, right: left + radius, bottom: top + radius }
    })
}

/// Reserve the agent before dividing the page area, so a split never resizes just one tab.
fn agent_width(available: i32, preferred: i32, split: bool, scale: impl Fn(i32) -> i32) -> i32 {
    let page = scale(if split { 2 * SPLIT_MIN_PANE_DIP + SPLIT_DIVIDER_DIP } else { CONTENT_MIN_WIDTH_DIP });
    let limit = (available - page).max(scale(AGENT_MIN_DIP)).min((available - scale(96)).max(0));
    preferred.min(limit)
}

fn step_page_zoom(current: f64, zoom_in: bool) -> f64 {
    // Treat tiny platform rounding differences as the same zoom level.
    let epsilon = 0.001;
    if zoom_in {
        PAGE_ZOOM_LEVELS.into_iter().find(|&zoom| zoom > current + epsilon).unwrap_or(current)
    } else {
        PAGE_ZOOM_LEVELS.into_iter().rev().find(|&zoom| zoom < current - epsilon).unwrap_or(current)
    }
}

fn effective_sidebar_width(client_width: i32, preferred_dip: i32, scale: impl Fn(i32) -> i32) -> i32 {
    // Keep the sidebar usable when both minimum widths can't fit, while leaving at least half
    // the client to the page in very small restored windows.
    let sidebar_min = scale(SIDEBAR_MIN_DIP).min(client_width / 2);
    let sidebar_limit = (client_width - scale(CONTENT_MIN_WIDTH_DIP)).max(sidebar_min);
    scale(preferred_dip).min(sidebar_limit)
}

/// The popup frame in client coordinates and the webview bounds inside it.
fn command_bar_rects(card: Rect, height_dip: i32, split_picker: bool, scale: impl Fn(i32) -> i32) -> (Rect, Rect) {
    let (cw, ch) = (card.width(), card.height());
    let w = (cw - scale(40)).clamp(scale(COMMAND_MIN_WIDTH_DIP), scale(COMMAND_WIDTH_DIP)).min(cw);
    let top = (ch / 6).max(scale(24));
    let min_height = scale(COMMAND_MIN_HEIGHT_DIP).min(ch);
    // Give the webview the same height limit as the frame so long lists scroll
    // inside the visible popup, including when the window is resized.
    let inset = if split_picker { (top + scale(16)).max(scale(40)) } else { scale(40) };
    let max_height = (ch - inset).clamp(min_height, scale(COMMAND_MAX_HEIGHT_DIP));
    let h = scale(height_dip).clamp(min_height, max_height);
    let x = card.left + (cw - w) / 2;
    let y = card.top + top.min(ch - h);
    (Rect { left: x, top: y, right: x + w, bottom: y + h }, Rect { left: 0, top: 0, right: w, bottom: max_height })
}

/// Anchor the direction menu under the toolbar button and keep it within its card.
fn split_menu_rects(card: Rect, from_right: i32, height: i32, scale: impl Fn(i32) -> i32) -> (Rect, Rect) {
    let inset = scale(6).min(card.width() / 2);
    let width = scale(176).min(card.width() - 2 * inset);
    let top = (card.top + scale(TOOLBAR_HEIGHT_DIP + 4)).min(card.bottom);
    let max_height = scale(114).min(card.bottom - top);
    let left = (card.right - from_right.clamp(0, card.width()) - width)
        .clamp(card.left + inset, card.right - inset - width);
    let frame = Rect { left, top, right: left + width, bottom: top + scale(height).min(max_height) };
    (frame, Rect { left: 0, top: 0, right: width, bottom: max_height })
}

/// Center a popup inside its host, keeping room around it even in a small window.
fn centered_popup_rects(card: Rect, width_dip: i32, height: i32, max_height_dip: i32, scale: impl Fn(i32) -> i32) -> (Rect, Rect) {
    let inset = scale(20).min(card.width().min(card.height()) / 8);
    let width = scale(width_dip).min(card.width() - 2 * inset);
    let max_height = scale(max_height_dip).min(card.height() - 2 * inset);
    let height = scale(height).min(max_height);
    let left = card.left + (card.width() - width) / 2;
    let top = card.top + (card.height() - height) / 2;
    (Rect { left, top, right: left + width, bottom: top + height }, Rect { left: 0, top: 0, right: width, bottom: max_height })
}

/// Split pane widths can shrink on small windows while leaving room to drag the divider.
fn split_min_width(available: i32, desired: i32) -> i32 {
    desired.min((available / 3).max(1)).min(available / 2)
}

fn split_rects(full: Rect, divider: i32, minimum: i32, ratio: u16) -> [Rect; 2] {
    let divider = divider.min((full.width() - 2).max(0));
    let available = (full.width() - divider).max(0);
    let scale = i64::from(session::SPLIT_RATIO_SCALE);
    let min = split_min_width(available, minimum);
    let left_width = ((i64::from(available) * i64::from(ratio) + scale / 2) / scale) as i32;
    let seam = full.left + left_width.clamp(min, available - min);
    [Rect { right: seam, ..full }, Rect { left: seam + divider, ..full }]
}

fn split_divider([left, right]: [Rect; 2]) -> Option<Rect> {
    (left.width() > 0 && right.width() > 0 && left.right < right.left && left.height() > 0)
        .then_some(Rect { left: left.right, right: right.left, ..left })
}

/// The resize cursor and click target extend into the adjacent cards.
pub fn split_hit_rect(line: Rect, hit_width: i32) -> Rect {
    let extra = (hit_width - line.width()).max(0);
    Rect { left: line.left - extra / 2, right: line.right + (extra - extra / 2), ..line }
}

pub enum SplitResize {
    Start(i32),
    Drag(i32),
    Finish(i32),
    Cancel,
    Reset,
}

#[derive(Clone, Copy)]
struct SplitGeometry {
    full: Rect,
    line: Rect,
    minimum: i32,
    ratio: u16,
}

#[derive(Clone, Copy)]
struct SplitDrag {
    start: SplitGeometry,
    pointer: i32,
    preview: Option<Rect>,
}

impl SplitDrag {
    fn fits(self, geometry: SplitGeometry) -> bool {
        self.start.full == geometry.full
            && self.start.line.width() == geometry.line.width()
            && self.start.minimum == geometry.minimum
    }

    fn ratio_at(self, x: i32) -> u16 {
        let start_width = self.start.line.left - self.start.full.left;
        let available = self.start.full.width() - self.start.line.width();
        let min = split_min_width(available, self.start.minimum);
        let width = (start_width + (x - self.pointer)).clamp(min, available - min);
        if width == start_width {
            // A click or a drag back to the starting seam preserves even a clamped saved ratio.
            return self.start.ratio;
        }
        ((i64::from(width) * i64::from(session::SPLIT_RATIO_SCALE) + i64::from(available / 2)) / i64::from(available)) as u16
    }
}

#[derive(Debug, PartialEq)]
enum SplitResizeChange {
    Divider(Rect),
    Ratio(u16),
}

fn split_resize_change(
    drag: &mut Option<SplitDrag>, geometry: SplitGeometry, action: SplitResize, live: bool,
) -> Option<SplitResizeChange> {
    let restore = if drag.is_some_and(|drag| !drag.fits(geometry)) {
        drag.take().and_then(|drag| drag.preview).map(|_| SplitResizeChange::Divider(geometry.line))
    } else {
        None
    };
    if restore.is_some() && !matches!(action, SplitResize::Start(_) | SplitResize::Reset) {
        return restore;
    }
    let ratio = match action {
        SplitResize::Start(pointer) => {
            *drag = Some(SplitDrag { start: geometry, pointer, preview: None });
            return restore;
        }
        SplitResize::Drag(x) if !live => {
            let drag = drag.as_mut()?;
            let ratio = drag.ratio_at(x);
            let line = split_divider(split_rects(geometry.full, geometry.line.width(), geometry.minimum, ratio))?;
            return (drag.preview.replace(line).unwrap_or(geometry.line) != line).then_some(SplitResizeChange::Divider(line));
        }
        SplitResize::Drag(x) | SplitResize::Finish(x) => drag.as_ref()?.ratio_at(x),
        SplitResize::Cancel => geometry.ratio,
        SplitResize::Reset => SPLIT_EVEN_RATIO,
    };
    let preview = if matches!(action, SplitResize::Drag(_)) {
        None
    } else {
        drag.take().and_then(|drag| drag.preview)
    };
    if ratio != geometry.ratio {
        Some(SplitResizeChange::Ratio(ratio))
    } else {
        preview
            .filter(|&line| line != geometry.line)
            .map(|_| SplitResizeChange::Divider(geometry.line))
            .or(restore)
    }
}

/// What a tab's webview reports about its page. Each field is `None` if it couldn't be read
/// (or the platform can't tell).
#[derive(Default)]
pub struct PageState {
    pub url: Option<String>,
    pub title: Option<String>,
    pub can_back: Option<bool>,
    pub can_forward: Option<bool>,
    pub audible: Option<bool>,
    pub muted: Option<bool>,
    pub favicon: Option<String>,
}

/// WebKit tabs do not report full screen, suspend or the frame signal.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub enum Event {
    EnvironmentReady(u64, Result<platform::Env, String>),
    #[cfg(windows)]
    BrowserProcessExited(u64),
    UiViewReady(u64, Surface, Result<View, String>),
    FromUiView(u64, Box<Event>),
    UiRendererExited(Surface),
    TabViewReady(TabViewId, Result<View, String>),
    FromTabView(TabViewId, Box<Event>),
    UiMessage(Surface, String),
    TabUpdated(TabId),
    #[cfg(target_os = "macos")]
    TabProvisional(TabId),
    TabNavigating(TabId, String),
    #[cfg(windows)]
    TabDocumentReady(TabId),
    TabNavigationAborted(TabId),
    #[cfg(target_os = "macos")]
    TabNavigationFailed(TabId, u64, String),
    TabLoaded(TabId),
    TabBackground(TabId, String),
    /// The page's icon URL as JSON, from `platform::FAVICON_SCRIPT`.
    TabFavicon(TabId, String),
    /// A page posted FRAME_MESSAGE + nonce.
    TabFramed(String),
    OpenInNewTab(String),
    #[cfg(windows)]
    PopupRequested(TabViewId, String, platform::PopupRequest),
    #[cfg(target_os = "macos")]
    PopupReady(TabViewId, TabViewId, String, Result<View, String>),
    /// A profile's site data was cleared ("Sign out of everything"): reload its tabs.
    ProfileCleared(ProfileId),
    TabCloseRequested(TabId),
    TabFullscreenChanged(TabId),
    TabSuspended(TabId, bool),
    TabCrashed(TabId),
    /// A tab's webview took keyboard focus (in split view, a click on the other side).
    TabFocused(TabId),
    /// The user clicked or typed in a tab's page (`USER_INPUT_MESSAGE`).
    TabUserInput(TabId),
    Command(Command),
    CommandBarDeactivated,
    Resize,
    SplitResize(SplitResize),
    /// A script or DevTools call for the agent finished: its request number and result (JSON).
    Script(u64, Result<String, String>),
    /// The new tab page in this tab asked for something ("ask" the agent, "go" somewhere).
    NewTabMessage(TabId, String),
    SettingsMessage(TabId, String),
    LibraryMessage(TabId, String),
    #[cfg(target_os = "macos")]
    LaunchUrls(Vec<String>),
    ArcPicked(ArcPicker, Option<PathBuf>),
    ArcImported(arc_import::Report),
    ArcMerged(settings::Merge),
    /// `ui/page-entry.js` in a web page posted this (after ENTRY_MESSAGE): untrusted.
    PageEntry(TabId, String),
    /// The page's selection, for Ask (Ctrl+Shift+J), as JSON.
    PageSelection(TabId, String),
    /// "Ask the agent about this" in the page's context menu, on what was under the pointer
    /// (from the engine's own event, not the page): {kind, text, url, src, alt}.
    ContextAsk(TabId, Value),
    /// From a worker thread (a model request, a sign-in).
    Agent(WorkerEvent),
    Update(update::Report),
    /// A download in a tab started, or ended.
    Download(Download),
    /// The folder the user picked to share with the agent (None: cancelled).
    FolderPicked(Option<PathBuf>),
    /// The hold-to-talk key, Esc or focus for dictation, or what the recognizer heard.
    Voice(VoiceInput),
}

/// A download in a tab, as the platform reports it: once when it starts and again when it ends.
#[derive(Clone, Debug)]
pub struct Download {
    /// Unique for this run of the browser.
    pub id: u64,
    pub tab: TabId,
    /// Where the file is (being) saved.
    pub path: PathBuf,
    pub state: DownloadState,
    pub bytes: u64,
}

/// The browser's own HTML surfaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Sidebar,
    SidebarToggle,
    CommandBar,
    /// The toolbar of card pane 0 or 1 (the right side of a split).
    Toolbar(usize),
    /// The full-height agent sidebar.
    Agent,
    /// The agent's dock: a small card over the page while it works with the panel closed.
    AgentDock,
}

const UI_SURFACES: [Surface; 7] = [
    Surface::Sidebar, Surface::SidebarToggle, Surface::CommandBar, Surface::Toolbar(0),
    Surface::Toolbar(1), Surface::Agent, Surface::AgentDock,
];

impl Surface {
    pub fn is_window_chrome(self) -> bool {
        matches!(self, Self::Sidebar | Self::SidebarToggle | Self::Toolbar(_))
    }

    pub fn url(self) -> &'static str {
        match self {
            Surface::Sidebar => UI_URL,
            Surface::SidebarToggle => SIDEBAR_TOGGLE_URL,
            Surface::CommandBar => COMMAND_URL,
            Surface::Toolbar(_) => TOOLBAR_URL,
            Surface::Agent | Surface::AgentDock => AGENT_URL,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Command {
    NewTab,
    Settings,
    CloseTab,
    ReopenClosedTab,
    /// Ctrl+L: the command bar, editing the current page's address.
    EditAddress,
    CopyTabUrl,
    NextTab,
    PrevTab,
    /// 0-based index; `usize::MAX` selects the last tab.
    SelectTab(usize),
    Reload,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ToggleSidebar,
    ToggleFullscreen,
    /// Ctrl+D: bookmark the page, or remove its bookmark.
    ToggleBookmark,
    /// Ctrl+\: show the tab beside the last one used, or separate a split.
    ToggleSplit,
    /// Alt+1…9: 0-based index into the spaces.
    SelectSpace(usize),
    /// Open or close the agent panel.
    ToggleAgent,
    /// Esc while the agent works: say no to its question, or stop it.
    StopAgent,
    /// Ctrl+Shift+J: ask the agent about the selection (or the page).
    AskSelection,
}

/// Window commands from the UI. They run after the current batch of events, once `Browser`
/// is no longer borrowed: minimize/maximize/move re-enter the event handling (and moving
/// runs a modal loop on Windows).
pub enum WindowAction {
    Minimize,
    Maximize,
    Restore,
    Close,
    /// Start moving the window from where the cursor is (the sidebar's top row).
    Drag,
    /// Ask the user for a folder to share with the agent (the system's folder picker, a modal
    /// loop); `Event::FolderPicked` follows.
    PickFolder,
    PickArc(ArcPicker),
    /// Open a file with its app, or show it in its folder (the agent's outputs and downloads).
    OpenFile(PathBuf),
    RevealFile(PathBuf),
}

/// What the command bar was opened for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CommandMode {
    /// Ctrl+T: what you pick opens in a new tab.
    NewTab,
    /// Ctrl+L: edit the current page's address.
    Current,
    /// Search archived tabs and reopen one.
    Archive,
    /// Pick a second tab to show beside this tab.
    Split(TabId),
    /// The toolbar asks which side will hold the new pane.
    SplitSide { source: TabId, from_right_dip: i32, keyboard: bool },
    /// A tab picker occupying an empty pane beside the source tab.
    SplitPreview(TabId, SplitSide),
    /// Sidebar dialogs use the floating window so the sidebar's native clipping never applies.
    DeleteSpace(SpaceId),
    Appearance,
    Updates { confirm: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SplitSide {
    Left,
    Right,
}

impl SplitSide {
    fn parse(side: &Value) -> Option<Self> {
        match side.as_str()? {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    fn index(self) -> usize {
        usize::from(self == Self::Right)
    }
}

impl CommandMode {
    fn is_dialog(self) -> bool {
        matches!(self, Self::DeleteSpace(_) | Self::Updates { .. })
    }

    fn is_split_picker(self) -> bool {
        matches!(self, Self::Split(_) | Self::SplitSide { .. } | Self::SplitPreview(..))
    }

    fn name(self) -> &'static str {
        match self {
            CommandMode::NewTab => "newTab",
            CommandMode::Current => "current",
            CommandMode::Archive => "archive",
            CommandMode::Split(_) | CommandMode::SplitPreview(..) => "split",
            CommandMode::SplitSide { .. } => "splitSide",
            CommandMode::Appearance => "appearance",
            CommandMode::DeleteSpace(_) => "deleteSpace",
            CommandMode::Updates { .. } => "updates",
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// How far along a tab last used at `last_used` is toward being archived, from 0 (just used)
/// to 1, in steps of a tenth so the sidebar isn't sent a new state every second.
fn aging(now: u64, last_used: u64, archive_after: u64) -> f64 {
    let f = now.saturating_sub(last_used) as f64 / archive_after.max(1) as f64;
    (f.min(1.0) * 10.0).floor() / 10.0
}

// Which tabs to archive, suspend, close, park and save (spec 08's agent tabs), over plain tab
// data so they're testable without a window. `keep` is what must stay: tabs on screen, each
// space's shown tab, tabs a busy task holds.

/// Today tabs left alone for `after` seconds go to the archive. Not pinned tabs, tabs playing
/// sound, tabs in `keep`, or agent tabs (those close on their own, `expired_agent_tabs`).
fn idle_tabs(tabs: &[Tab], now: u64, after: u64, keep: &[TabId]) -> Vec<TabId> {
    tabs.iter()
        .filter(|t| {
            t.pin.is_none()
                && t.owner.is_none()
                && !t.audible
                && !keep.contains(&t.id)
                && now.saturating_sub(t.last_used) >= after
        })
        .map(|t| t.id)
        .collect()
}

/// If one side of a split disappears, keep the other side in view, even
/// across groups or when only one of the two tabs was pinned.
fn replacement_tab(tabs: &[Tab], space: SpaceId, gone: TabId, order: &[TabId], before: &[TabId], load_pinned: bool) -> Option<TabId> {
    let here: HashMap<_, _> = tabs.iter().filter(|t| t.id != gone && t.space == space && t.owner.is_none())
        .map(|t| (t.id, !t.unloaded())).collect();
    let pos = order.iter().position(|&t| t == gone).unwrap_or(0);
    before.iter().chain(&order[pos..]).chain(order[..pos].iter().rev())
        .copied().find(|id| here.get(id) == Some(&true))
        .or_else(|| order.iter().copied().find(|id| load_pinned && here.contains_key(id)))
}

/// Tabs idle for `after` that can be frozen: not in `keep`, not frozen (or freezing) already.
fn suspendable(tabs: &[Tab], now: Instant, after: Duration, keep: &[TabId]) -> Vec<TabId> {
    tabs.iter()
        .filter(|t| !keep.contains(&t.id) && !t.suspended && !t.suspending && !t.audible && !t.loading
            && now.duration_since(t.last_active) >= after)
        .map(|t| t.id)
        .collect()
}

/// Agent tabs whose time is up (`agent_until`), unless in `keep` (a task works in it again, or
/// it's on screen).
fn expired_agent_tabs(tabs: &[Tab], now: Instant, keep: &[TabId]) -> Vec<TabId> {
    tabs.iter()
        .filter(|t| t.owner.is_some() && t.agent_until.is_some_and(|u| now >= u) && !keep.contains(&t.id))
        .map(|t| t.id)
        .collect()
}

/// Which tabs to park (held by a task, off screen, with a webview: `has_view`) and which to let
/// go of (parked, but no longer held or now on screen).
fn park_changes(tabs: &[Tab], held: &[TabId], shown: &[TabId], has_view: impl Fn(&Tab) -> bool) -> (Vec<TabId>, Vec<TabId>) {
    let park = |t: &Tab| held.contains(&t.id) && !shown.contains(&t.id) && has_view(t);
    let on = tabs.iter().filter(|t| park(t)).map(|t| t.id).collect();
    let off = tabs.iter().filter(|t| t.parked && !park(t)).map(|t| t.id).collect();
    (on, off)
}

/// The tabs the session keeps: not agent tabs, not tabs in a temporary profile (16).
fn persisted_tabs<'a>(tabs: &'a [Tab], profiles: &'a Profiles) -> impl Iterator<Item = &'a Tab> {
    tabs.iter().filter(|t| t.owner.is_none() && !t.profile.and_then(|p| profiles.get(p)).is_some_and(|p| p.temporary))
}

fn saved_url(t: &Tab) -> &str {
    t.pending_url.as_deref().filter(|_| t.view.is_none()).unwrap_or(&t.url)
}

fn saved_title(t: &Tab) -> &str {
    if t.crashed { "" } else { &t.title }
}

/// Check the live fields without constructing JSON, copying page strings or remapping indexes.
fn session_hash(tabs: &[Tab], spaces: &[Space], split: Option<Split>, space: SpaceId, profiles: &Profiles) -> DefaultHasher {
    let mut hash = DefaultHasher::new();
    for t in persisted_tabs(tabs, profiles) {
        (t.id, saved_url(t), saved_title(t), &t.favicon, t.space, &t.group, &t.color, &t.pin, t.last_used, t.profile).hash(&mut hash);
    }
    for s in spaces {
        s.appearance.hash(&mut hash);
        (s.id, &s.name, &s.color, s.active, s.profile, &s.arc_source, &s.tab_groups, &s.collapsed_tab_groups).hash(&mut hash);
    }
    for p in profiles.iter().filter(|p| !p.temporary) {
        (p.id, &p.name, &p.color, p.store).hash(&mut hash);
    }
    (split, space, profiles.last_id()).hash(&mut hash);
    hash
}

#[cfg(test)]
fn saved_tabs<'a>(tabs: &'a [Tab], profiles: &'a Profiles) -> Vec<&'a Tab> {
    persisted_tabs(tabs, profiles).collect()
}

/// Give affected spaces fresh stores before closing tabs. Closing a last tab
/// can immediately create a replacement in the space's new profile.
fn forget_profile(tabs: &[Tab], spaces: &mut [Space], profiles: &mut Profiles, id: ProfileId) -> Vec<TabId> {
    for sp in spaces.iter_mut().filter(|sp| sp.profile == Some(id)) {
        sp.profile = Some(profiles.add_for_space(&sp.name, &sp.color));
    }
    tabs.iter().filter(|t| t.profile == Some(id)).map(|t| t.id).collect()
}

fn session_snapshot(tabs: &[Tab], spaces: &[Space], split: Option<Split>, space: SpaceId, profiles: &Profiles) -> session::Session {
    let saved: Vec<_> = persisted_tabs(tabs, profiles).collect();
    let tab_indexes: HashMap<_, _> = saved.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let space_indexes: HashMap<_, _> = spaces.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let tab_index = |id: TabId| tab_indexes.get(&id).copied();
    let space_index = |id: SpaceId| space_indexes.get(&id).copied().unwrap_or(0);
    let page = |url: &str, title: &str, favicon: &str| session::SavedPage { url: url.into(), title: title.into(), favicon: favicon.into() };
    let (saved_profiles, next_profile) = profiles.to_saved();
    let split_tabs = split.and_then(|s| Some((tab_index(s.left)?, tab_index(s.right)?)));
    session::Session {
        tabs: saved.into_iter().map(|t| session::SavedTab {
            page: page(saved_url(t), saved_title(t), &t.favicon),
            space: space_index(t.space),
            group: t.group.clone(),
            color: t.color.clone(),
            pin: t.pin.as_ref().map(|p| page(&p.url, &p.title, &p.favicon)),
            last_used: t.last_used,
            profile: profiles.existing(t.profile),
        }).collect(),
        spaces: spaces.iter().map(|s| session::SavedSpace {
            appearance: s.appearance.clone(),
            name: s.name.clone(),
            color: s.color.clone(),
            active: s.active.and_then(tab_index),
            profile: profiles.existing(s.profile),
            arc_source: s.arc_source.clone(),
            tab_groups: s.tab_groups.clone(),
            collapsed_tab_groups: s.collapsed_tab_groups.clone(),
        }).collect(),
        space: space_index(space),
        split: split_tabs,
        split_ratio: split.filter(|_| split_tabs.is_some()).map(|s| s.ratio),
        profiles: saved_profiles,
        next_profile,
        ..Default::default()
    }
}

#[cfg(test)]
fn session_value(tabs: &[Tab], spaces: &[Space], split: Option<Split>, space: SpaceId, profiles: &Profiles) -> Value {
    session::serialize(&session_snapshot(tabs, spaces, split, space, profiles))
}

thread_local! {
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
    static WINDOW_ACTIONS: RefCell<Vec<WindowAction>> = const { RefCell::new(Vec::new()) };
    /// The agent is working (Esc stops it), readable without borrowing the browser.
    static AGENT_BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Events from worker threads, moved into `QUEUE` when the UI thread drains it.
static WORKER_QUEUE: Mutex<VecDeque<WorkerEvent>> = Mutex::new(VecDeque::new());
static UPDATE_QUEUE: Mutex<VecDeque<update::Report>> = Mutex::new(VecDeque::new());

// Consecutive notifications read the same live native state. Keep ordering across
// navigation, focus, input and view replacement, which can change what a refresh means.
fn queue_event(queue: &mut VecDeque<Event>, event: Event) -> bool {
    let duplicate = match (queue.back(), &event) {
        (Some(Event::Resize), Event::Resize) => true,
        (Some(Event::FromTabView(a, prev)), Event::FromTabView(b, next)) if a == b =>
            matches!((&**prev, &**next), (Event::TabUpdated(i), Event::TabUpdated(j)) if i == j),
        _ => false,
    };
    if !duplicate {
        queue.push_back(event);
    }
    !duplicate
}

/// Queue an event for the UI thread. Safe to call from any webview callback.
pub fn post(event: Event) {
    if QUEUE.with(|q| queue_event(&mut q.borrow_mut(), event)) {
        platform::wake();
    }
}

/// Queue an event from a worker thread, and wake the UI thread.
pub fn post_from_worker(event: WorkerEvent) {
    if let Ok(mut q) = WORKER_QUEUE.lock() {
        q.push_back(event);
    }
    platform::wake_any_thread();
}

pub fn agent_busy() -> bool {
    AGENT_BUSY.get()
}

pub fn post_update(event: update::Report) {
    if let Ok(mut queue) = UPDATE_QUEUE.lock() {
        queue.push_back(event);
    }
    platform::wake_any_thread();
}

pub fn drain_events() {
    let from_workers: Vec<WorkerEvent> = WORKER_QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
    if !from_workers.is_empty() {
        QUEUE.with(|q| q.borrow_mut().extend(from_workers.into_iter().map(Event::Agent)));
    }
    if let Ok(mut updates) = UPDATE_QUEUE.lock() {
        QUEUE.with(|q| q.borrow_mut().extend(updates.drain(..).map(Event::Update)));
    }
    settings::drain_imports();
    with_browser(|browser| {
        for mut launch in crate::instance::drain() {
            if !browser.recent_launches.contains(&launch.id) {
                browser.open_forwarded_urls(std::mem::take(&mut launch.urls));
                if browser.recent_launches.len() == 128 {
                    browser.recent_launches.pop_front();
                }
                browser.recent_launches.push_back(std::mem::take(&mut launch.id));
            }
            launch.accept();
        }
    });
    let heard = crate::voice::drain();
    if !heard.is_empty() {
        QUEUE.with(|q| q.borrow_mut().extend(heard.into_iter().map(|r| Event::Voice(VoiceInput::Report(r)))));
    }
    // Native calls may queue more callbacks synchronously. Yield to input, painting
    // and timers between batches even if a renderer never stops sending updates.
    let started = Instant::now();
    loop {
        let Some(event) = QUEUE.with(|q| q.borrow_mut().pop_front()) else {
            break;
        };
        let deferred = BROWSER.with(|b| match b.try_borrow_mut() {
            Ok(mut guard) => {
                if let Some(browser) = guard.as_mut() {
                    browser.handle(event);
                }
                None
            }
            Err(_) => Some(event),
        });
        if let Some(event) = deferred {
            // Re-entered while the browser was busy: try again on the next wakeup.
            QUEUE.with(|q| q.borrow_mut().push_front(event));
            platform::wake();
            return;
        }
        if started.elapsed() >= Duration::from_millis(8) {
            if QUEUE.with(|q| !q.borrow().is_empty()) {
                platform::wake();
            }
            break;
        }
    }
    with_browser(|b| b.flush_ui_state());
    let actions = WINDOW_ACTIONS.with(|a| std::mem::take(&mut *a.borrow_mut()));
    platform::run_window_actions(actions);
}

/// Run `f` on the browser if it isn't already borrowed further up the stack.
pub fn with_browser(f: impl FnOnce(&mut Browser)) -> bool {
    BROWSER.with(|b| match b.try_borrow_mut() {
        Ok(mut guard) => {
            if let Some(browser) = guard.as_mut() {
                f(browser);
            }
            true
        }
        Err(_) => false,
    })
}

/// Resize must never be lost, so if the browser is busy, replay it later.
pub fn with_browser_or_defer(f: impl FnOnce(&mut Browser) + Copy) {
    if !with_browser(f) {
        post(Event::Resize);
    }
}

/// Returns whether the window should open maximized (as it was when last closed).
pub fn start(host: Host, urls: Vec<String>, palette: Palette) -> Result<bool, String> {
    let env_secs = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
    let suspend_after = env_secs("BROWSER_SUSPEND_SECS").map(Duration::from_secs).unwrap_or(DEFAULT_SUSPEND_AFTER);
    let (writer, loaded) = storage::Writer::open(session::user_data_dir()).map_err(|err| format!("Couldn’t open browser storage. {err}"))?;
    if loaded.session_issue.is_none() { appearance::collect_images(); }
    let storage_issue = [loaded.session_issue, loaded.library_issue.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let mut library = loaded.library;
    library.dirty |= loaded.library_issue.is_some();
    library.prune(now_secs());

    let mut browser = Browser {
        host,
        palette,
        env_ready: false,
        env_generation: 1,
        ui: None,
        ui_ready: false,
        ui_dirty: true,
        editor: appearance::Editor::default(),
        theme_sent: None,
        sidebar_sent: Value::Null,
        updater: Updater::new(),
        settings: settings::State::default(),
        command: None,
        command_ready: false,
        command_open: false,
        command_shown: false,
        command_pending: None,
        split_menu_dismiss_at: None,
        command_height_dip: COMMAND_MIN_HEIGHT_DIP,
        command_bounds: Rect::default(),
        command_mode: CommandMode::NewTab,
        toolbars: [None, None],
        toolbar_ready: [false; 2],
        toolbar_sent: [String::new(), String::new()],
        toolbar_bounds: [Rect::default(); 2],
        tabs: Vec::new(),
        active: None,
        spaces: Vec::new(),
        space: 0,
        next_space_id: 1,
        split: None,
        split_drag: None,
        closed: Vec::new(),
        library,
        library_saved_at: Instant::now(),
        writer,
        storage_issue,
        storage_error: None,
        recent_launches: VecDeque::new(),
        archive_after: env_secs("BROWSER_ARCHIVE_SECS").unwrap_or(DEFAULT_ARCHIVE_AFTER_SECS),
        fullscreen: false,
        minimized: false,
        maximized: false,
        split_pane_shown: false,
        sidebar_size: (0, 0),
        sidebar_width_sent: None,
        sidebar_docked: true,
        peek: false,
        slide: None,
        peek_left_at: None,
        peek_armed: true,
        sidebar_width_dip: SIDEBAR_DEFAULT_DIP,
        interface_font_scale: 100,
        performance: performance::Runtime::default(),
        sidebar_toggle: None,
        sidebar_toggle_ready: false,
        sidebar_toggle_sent: None,
        suspend_after,
        ui_dir: ui_dir(),
        submitted_session: None,
        frame_nonce: 0,
        retiring: Vec::new(),
        swap_pending: None,
        retiring_rects: [Rect::default(); 2],
        closing: Vec::new(),
        profiles: Profiles::default(),
        agent: agent_run::AgentUi::load(),
        outside: outside::OutsideUi::start(),
        voice: voice_run::VoiceUi::load(),
        archived_flash: None,
    };

    let mut maximized = false;
    let saved = loaded.session;
    if let Some(s) = &saved {
        if let Some(w) = s.sidebar_width {
            browser.sidebar_width_dip = w.clamp(SIDEBAR_MIN_DIP, SIDEBAR_MAX_DIP);
        }
        browser.sidebar_docked = s.sidebar_docked.unwrap_or(true);
        browser.performance.prefs = s.performance.clone();
        browser.sample_resources();
        browser.interface_font_scale = s.interface_font_scale.unwrap_or(100);
        if let Some((r, max)) = s.window {
            let rect = Rect { left: r[0], top: r[1], right: r[2], bottom: r[3] };
            if rect.width() > 200 && rect.height() > 200 && browser.host.restore_placement(rect) {
                maximized = max;
            }
        }
    }
    let fresh = saved.is_none();
    match saved {
        Some(s) => browser.restore(s),
        None => {
            browser.add_space(String::new(), String::new());
        }
    }
    browser.open_launch_urls(urls);
    if browser.active.is_none() {
        browser.open_tab(NEW_TAB_URL.to_string(), true, None);
        if fresh {
            // Start with the command bar open, ready to type where to go.
            browser.command_pending = Some(CommandMode::Current);
        }
    }
    browser.update_peek_timer();
    browser.host.set_timer(TIMER_SUSPEND, SUSPEND_CHECK_MS);
    browser.host.set_timer(TIMER_SESSION, SESSION_SAVE_MS);
    if !cfg!(test) {
        browser.host.set_timer(TIMER_UPDATE, 8000);
    }
    browser.routines_start();
    BROWSER.with(|b| *b.borrow_mut() = Some(browser));

    platform::start_environment(1)?;
    platform::wake();
    Ok(maximized)
}

pub fn prepare_quit() -> Result<(), String> {
    BROWSER.with(|browser| {
        let mut browser = browser.try_borrow_mut().map_err(|_| "Browser is busy. Try closing the window again.".to_string())?;
        browser.as_mut().map_or(Ok(()), Browser::prepare_storage_for_quit)
    })
}

pub fn shutdown() {
    BROWSER.with(|b| {
        if let Ok(mut guard) = b.try_borrow_mut() {
            if let Some(mut browser) = guard.take() {
                let saved = browser.flush_storage().is_ok();
                browser.agent.save_chats(true);
                if let Err(error) = browser.agent.shutdown() {
                    let message = format!("Some chat changes couldn't be saved. {error}");
                    log(&message);
                    browser.host.notify("Chat save failed", &message, 0);
                }
                if saved {
                    browser.updater.apply(false);
                }
                browser.close_all();
            }
        }
    });
}

/// The UI folder ships next to the exe (or in the macOS bundle's Resources folder).
/// Development builds read the same assets from ui/, including bundles built by browser-ui/.
fn ui_dir() -> String {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let shipped =
        exe_dir.into_iter().flat_map(|d| [d.join("ui"), d.join("../Resources/ui")]).find(|d| d.join("chrome.html").exists());
    shipped
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
        .to_string_lossy()
        .into_owned()
}

fn normalize_cli_url(url: &str) -> String {
    if url.contains("://") || url.starts_with("about:") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

/// "rgb(1, 2, 3)" -> (1, 2, 3)
fn parse_rgb(css: &str) -> Option<Rgb> {
    let inner = css.trim_matches('"').split_once('(')?.1.trim_end_matches(')');
    let mut n = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
    let (r, g, b) = (n.next()??, n.next()??, n.next()??);
    Some((r as u8, g as u8, b as u8))
}

struct Tab {
    id: TabId,
    view: Option<View>,
    /// The webview is being created.
    creating: bool,
    view_id: Option<TabViewId>,
    #[cfg(windows)]
    popup: Option<(TabViewId, platform::PopupRequest)>,
    /// WebKit may turn a popup's first navigation into a download without committing a page.
    #[cfg(target_os = "macos")]
    popup: Option<TabViewId>,
    /// URL to load once the webview exists.
    pending_url: Option<String>,
    /// Retry target for a failed navigation or a request stopped during
    /// controller creation. An existing document keeps its own address.
    retry_url: Option<String>,
    light_url: Option<String>,
    light_retry: bool,
    /// Bounds last given to the webview.
    bounds: Rect,
    url: String,
    /// An explicit navigation can go to about:blank, which is also a new controller's
    /// placeholder source until the requested page starts loading.
    navigating_to_blank: bool,
    title: String,
    favicon: String,
    loading: bool,
    /// A committed document may be probed for a useful first read before load finishes.
    document_ready: bool,
    can_back: bool,
    can_forward: bool,
    crashed: bool,
    audible: bool,
    muted: bool,
    last_active: Instant,
    suspended: bool,
    suspending: bool,
    /// The page's background color.
    background: Rgb,
    space: SpaceId,
    group: Option<String>,
    color: Option<String>,
    /// Pinned: the tab's own page, which it goes back to when closed.
    pin: Option<Page>,
    /// When it was last on screen, in Unix seconds (for archiving; survives restarts).
    last_used: u64,
    /// Which card pane its webview lives in (0, or 1 for the right side of a split).
    pane: usize,
    /// Last URL counted as a visit in history.
    recorded_url: String,
    /// An agent tab: opened by this background task, shown in the space's Agent group, muted,
    /// not saved with the session. `None` for the user's tabs (and once the user keeps it).
    owner: Option<TaskId>,
    /// When an agent tab closes by itself: set when its task ends (`AGENT_TAB_LINGER`).
    agent_until: Option<Instant>,
    /// Off screen but kept rendering, outside its card (`Browser::park_agent_tabs`).
    parked: bool,
    /// Its profile (16): its own cookies and site storage. None: the main profile.
    profile: Option<ProfileId>,
    /// The profile its webview is in (or is being made in); when it differs from `profile`
    /// the tab moved to another profile and gets a new webview.
    view_profile: Option<ProfileId>,
}

impl Tab {
    fn new(id: TabId, url: String, title: String, favicon: String, asleep: bool, space: SpaceId) -> Self {
        Tab {
            id,
            view: None,
            creating: false,
            view_id: None,
            popup: None,
            pending_url: Some(url.clone()),
            retry_url: None,
            light_url: None,
            light_retry: false,
            bounds: Rect::default(),
            url,
            navigating_to_blank: false,
            title,
            favicon,
            loading: false,
            document_ready: false,
            can_back: false,
            can_forward: false,
            crashed: false,
            audible: false,
            muted: false,
            last_active: Instant::now(),
            suspended: asleep,
            suspending: false,
            background: WHITE,
            space,
            group: None,
            color: None,
            pin: None,
            last_used: now_secs(),
            pane: 0,
            recorded_url: String::new(),
            owner: None,
            agent_until: None,
            parked: false,
            profile: None,
            view_profile: None,
        }
    }

    fn page(&self) -> Page {
        Page::new(&self.url, &self.title, &self.favicon)
    }

    fn display_favicon(&self) -> &str {
        match self.url.as_str() {
            NEW_TAB_URL | SETTINGS_URL | LIBRARY_URL => platform::BRAND_ICON_URL,
            _ => &self.favicon,
        }
    }

    /// A pinned tab whose page isn't loaded (no webview).
    fn unloaded(&self) -> bool {
        self.pin.is_some() && self.view.is_none() && !self.creating && !self.crashed
    }

    fn accepts_view(&self, key: TabViewId) -> bool {
        self.view_id == Some(key) && self.view_profile == self.profile
    }

    fn begin_view(&mut self, key: TabViewId, pane: usize) {
        self.document_ready = false;
        self.retry_url = None;
        self.suspended = false;
        self.view_id = Some(key);
        self.view_profile = self.profile;
        self.creating = true;
        self.loading = true;
        self.pane = pane;
    }

    fn reset_view(&mut self) {
        self.view_id = None;
        self.document_ready = false;
        self.retry_url = None;
        self.light_url = None;
        self.light_retry = false;
        self.creating = false;
        self.view_profile = None;
        self.navigating_to_blank = false;
        self.can_back = false;
        self.can_forward = false;
        self.audible = false;
        self.muted = false;
        self.suspended = false;
        self.suspending = false;
        self.parked = false;
        self.bounds = Rect::default();
        self.popup.take();
    }

    fn fail_view(&mut self) {
        self.reset_view();
        self.crashed = true;
        self.loading = false;
    }

    fn load_url(&self) -> &str {
        self.pending_url.as_deref().unwrap_or(&self.url)
    }

    fn update_source(&mut self, url: String) -> bool {
        if !url.is_empty() && (url != "about:blank" || self.url.starts_with("about:blank") || self.navigating_to_blank) {
            self.url = url;
            return true;
        }
        false
    }

    // A single load generates several native notifications. Audio or history
    // button changes alone need no history scan, favicon copy or window title write.
    fn apply_state(&mut self, s: PageState) -> (bool, bool) {
        fn update<T: PartialEq>(slot: &mut T, value: Option<T>) -> bool {
            if let Some(value) = value && *slot != value {
                *slot = value;
                return true;
            }
            false
        }
        let mut page = false;
        if let Some(url) = s.url.filter(|url| *url != self.url) {
            page = self.update_source(url);
        }
        page |= update(&mut self.title, s.title);
        page |= update(&mut self.favicon, s.favicon);
        let mut controls = update(&mut self.can_back, s.can_back);
        controls |= update(&mut self.can_forward, s.can_forward);
        controls |= update(&mut self.audible, s.audible);
        controls |= update(&mut self.muted, s.muted);
        (page, controls)
    }

    fn stop_before_open(&mut self) {
        // The native controller may still arrive. Invalidate its identity so
        // setup_tab cannot navigate behind the user's back.
        let url = self.load_url().to_owned();
        self.reset_view();
        self.loading = false;
        self.retry_url = Some(url);
    }

    fn prepare_retry(&mut self) {
        self.pending_url = Some(self.load_url().to_owned());
        self.crashed = false;
        self.retry_url = None;
        self.loading = true;
    }

    fn view_error(&self) -> Option<&'static str> {
        if self.crashed && self.view.is_some() {
            Some("Page stopped responding")
        } else if self.retry_url.is_some() && self.view.is_none() {
            Some("Loading stopped")
        } else {
            (self.crashed || self.retry_url.is_some()).then_some("Could not open page")
        }
    }

    /// A suspension request may finish after the tab is shown or starts playing media.
    /// Return whether the caller needs to wake the native view again.
    fn finish_suspend(&mut self, ok: bool, in_use: bool) -> bool {
        self.suspending = false;
        self.suspended = ok && !self.crashed && !in_use && !self.audible && !self.loading;
        if !self.suspended {
            self.last_active = Instant::now();
        }
        ok && !self.crashed && !self.suspended
    }
}

/// Membership, sections and grouping have to match before individual rows can be replaced.
fn sidebar_order_matches(tabs: &[&Tab], previous: &[Value]) -> bool {
    tabs.len() == previous.len() && tabs.iter().zip(previous).all(|(tab, row)| {
        row["id"].as_u64() == Some(u64::from(tab.id))
            && row["pinned"].as_bool() == Some(tab.pin.is_some())
            && row["group"].as_str() == tab.group.as_deref()
    })
}

struct Space {
    appearance: Value,
    id: SpaceId,
    name: String,
    color: String,
    tab_groups: Vec<String>,
    collapsed_tab_groups: Vec<String>,
    /// The tab that was showing when you left this space.
    active: Option<TabId>,
    /// The profile its new tabs open in (16). None: the main profile.
    profile: Option<ProfileId>,
    arc_source: Option<String>,
}

/// Two tabs side by side. It shows whenever one of them is the active tab.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
struct Split {
    left: TabId,
    right: TabId,
    ratio: u16,
}

impl Split {
    fn has(&self, id: TabId) -> bool {
        self.left == id || self.right == id
    }
}

/// A tab's webview that has left the screen but is still showing, on top of the tab that
/// replaces it, until that one has drawn (`Browser::sync_views`).
struct Retiring {
    id: TabId,
    view: View,
    pane: usize,
    bounds: Rect,
    /// The tab is gone (closed or unloaded): close the view instead of hiding it.
    close: bool,
}

/// A script that has the page post `FRAME_MESSAGE` + `nonce` once it has drawn. Three
/// animation frames: the page lays out (at a new size, or after being shown), draws, and that
/// frame reaches the screen.
fn frame_signal_script(nonce: u32) -> String {
    format!(
        "requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => \
         window.chrome?.webview?.postMessage('{FRAME_MESSAGE}{nonce}'))))"
    )
}

struct Slide {
    start: Instant,
    duration: Duration,
    from: f32,
    to: f32,
    current: f32,
}

impl Slide {
    fn new(start: Instant, from: f32, to: f32) -> Self {
        Self { start, duration: SIDEBAR_SLIDE_DURATION.mul_f32((to - from).abs()), from, to, current: from }
    }

    fn advance(&mut self, now: Instant) -> bool {
        let elapsed = now.duration_since(self.start);
        if elapsed >= self.duration {
            self.current = self.to;
            return true;
        }
        let t = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        let progress = t * t * (3.0 - 2.0 * t);
        self.current = self.from + (self.to - self.from) * progress;
        false
    }
}

pub struct Browser {
    /// The native window, its panes and timers.
    host: Host,
    palette: Palette,
    /// The webview engine has started; webviews can be created.
    env_ready: bool,
    env_generation: u64,
    ui: Option<View>,
    ui_ready: bool,
    ui_dirty: bool,
    editor: appearance::Editor,
    theme_sent: Option<u64>,
    sidebar_sent: Value,
    updater: Updater,
    settings: settings::State,
    /// The command bar (Ctrl+T / Ctrl+L), a separate webview floating over the page.
    command: Option<View>,
    command_ready: bool,
    /// Asked to open.
    command_open: bool,
    /// On screen (its page has drawn what it was opened with).
    command_shown: bool,
    /// Opened before its page finished loading.
    command_pending: Option<CommandMode>,
    split_menu_dismiss_at: Option<Instant>,
    command_height_dip: i32,
    command_bounds: Rect,
    command_mode: CommandMode,
    /// The toolbar along the top of each card pane; each shows the tab in its pane.
    toolbars: [Option<View>; 2],
    toolbar_ready: [bool; 2],
    /// The state last posted to each toolbar, so an unchanged one isn't sent again.
    toolbar_sent: [String; 2],
    /// Bounds last given to each toolbar's webview, relative to its pane.
    toolbar_bounds: [Rect; 2],
    /// Every space's tabs. Within a space, pinned and today tabs each keep this order.
    tabs: Vec<Tab>,
    active: Option<TabId>,
    spaces: Vec<Space>,
    /// The space showing in the sidebar.
    space: SpaceId,
    next_space_id: SpaceId,
    split: Option<Split>,
    split_drag: Option<SplitDrag>,
    /// URLs of tabs closed by hand, for Ctrl+Shift+T.
    closed: Vec<(SpaceId, String)>,
    library: Library,
    library_saved_at: Instant,
    writer: storage::Writer,
    storage_issue: String,
    storage_error: Option<String>,
    recent_launches: VecDeque<String>,
    archive_after: u64,
    fullscreen: bool,
    minimized: bool,
    maximized: bool,
    /// The second card pane (the right side of a split) is shown.
    split_pane_shown: bool,
    sidebar_size: (i32, i32),
    sidebar_width_sent: Option<(i32, i32)>,
    sidebar_toggle: Option<View>,
    sidebar_toggle_ready: bool,
    sidebar_toggle_sent: Option<(&'static str, Rgb)>,
    /// Sidebar shown beside the page (false: hidden with Ctrl+S).
    sidebar_docked: bool,
    /// Hidden sidebar temporarily slid out over the page.
    peek: bool,
    /// A hover peek is sliding over the page.
    slide: Option<Slide>,
    /// When the cursor left the slid-out sidebar.
    peek_left_at: Option<Instant>,
    /// False right after the sidebar slides back, until the cursor leaves the window edge;
    /// stops it from sliding straight out again.
    peek_armed: bool,
    sidebar_width_dip: i32,
    interface_font_scale: u16,
    performance: performance::Runtime,
    suspend_after: Duration,
    ui_dir: String,
    /// Fingerprint of the current session snapshot submitted to the writer.
    submitted_session: Option<u64>,
    frame_nonce: u32,
    /// Outgoing tabs still on screen, over the incoming ones, until those have drawn.
    retiring: Vec<Retiring>,
    /// The nonce of the frame message that ends `retiring`.
    swap_pending: Option<u32>,
    /// The card panes `retiring` was set up for; if they change, it ends at once.
    retiring_rects: [Rect; 2],
    /// On-screen views of tabs that were just closed, for the next `sync_views`.
    closing: Vec<Retiring>,
    /// Saved and temporary profiles (16).
    profiles: Profiles,
    /// The agent, its panel and dock.
    agent: agent_run::AgentUi,
    /// Other apps using the browser (21).
    outside: outside::OutsideUi,
    voice: voice_run::VoiceUi,
    /// How many tabs were just archived for being left alone, and when.
    archived_flash: Option<(usize, Instant)>,
}

impl Browser {
    fn handle(&mut self, event: Event) {
        match event {
            Event::EnvironmentReady(generation, _) if generation != self.env_generation => {}
            Event::EnvironmentReady(_, Ok(env)) => {
                self.host.set_env(env);
                self.env_ready = true;
                // Queue visible documents before background launches and secondary UI surfaces.
                let visible = self.visible_tabs();
                for &id in &visible { self.ensure_webview(id); }
                for surface in UI_SURFACES {
                    self.create_ui_view(surface);
                }
                let wanted: Vec<_> = self.tabs.iter().filter(|t| !t.suspended && !visible.contains(&t.id)).map(|t| t.id).collect();
                for id in wanted { self.start_background(id); }
            }
            Event::EnvironmentReady(_, Err(e)) => fatal(&e),
            #[cfg(windows)]
            Event::BrowserProcessExited(generation) => {
                if generation == self.env_generation && self.env_ready {
                    self.recover_browser_process();
                }
            }
            Event::UiViewReady(generation, _, _) if generation != self.env_generation => {}
            Event::UiViewReady(_, surface, Ok(view)) => {
                if let Err(e) = self.setup_ui(surface, view) {
                    fatal(&format!("Could not create the browser UI: {e}"));
                }
            }
            Event::UiViewReady(_, _, Err(e)) => fatal(&format!("Could not create the browser UI: {e}")),
            Event::FromUiView(generation, event) => {
                if generation == self.env_generation && self.env_ready {
                    self.handle(*event);
                }
            }
            Event::UiRendererExited(surface) => self.recover_ui_renderer(surface),
            Event::TabViewReady(key, result) => self.tab_view_ready(key, result),
            Event::FromTabView(key, event) => {
                if self.tab(key.tab).is_some_and(|t| t.accepts_view(key) && t.view.is_some()) {
                    self.handle(*event);
                }
            }
            Event::UiMessage(Surface::Sidebar, msg) => self.on_ui_message(&msg),
            Event::UiMessage(Surface::SidebarToggle, msg) => self.on_sidebar_toggle_message(&msg),
            Event::UiMessage(Surface::CommandBar, msg) => self.on_command_message(&msg),
            Event::UiMessage(Surface::Toolbar(pane), msg) => self.on_toolbar_message(pane, &msg),
            Event::UiMessage(surface @ (Surface::Agent | Surface::AgentDock), msg) => self.on_agent_message(surface, &msg),
            Event::Script(req, result) => self.on_script(req, result),
            Event::NewTabMessage(id, msg) => self.on_new_tab_message(id, &msg),
            Event::SettingsMessage(id, msg) => self.on_settings_message(id, &msg),
            Event::LibraryMessage(id, msg) => self.on_library_message(id, &msg),
            #[cfg(target_os = "macos")]
            Event::LaunchUrls(urls) => self.open_forwarded_urls(urls),
            Event::ArcPicked(picker, path) => self.on_arc_picked(picker, path),
            Event::ArcImported(report) => self.on_arc_imported(report),
            Event::ArcMerged(merge) => self.on_arc_merged(merge),
            Event::PageEntry(id, msg) => self.on_page_entry(id, &msg),
            Event::PageSelection(id, json) => self.on_page_selection(id, &json),
            Event::ContextAsk(id, what) => self.on_context_ask(id, &what),
            Event::Agent(ev) => self.on_worker(ev),
            Event::Update(event) => {
                self.updater.receive(event);
                self.ui_dirty = true;
                self.send_settings();
            }
            Event::Download(d) => {
                #[cfg(target_os = "macos")]
                if d.state == DownloadState::InProgress {
                    self.dismiss_download_popup(&d);
                }
                if self.library.record_download(d.id, d.path.clone(), d.bytes, d.state.clone(), now_secs()) {
                    self.library_changed("downloads");
                }
                self.on_download(d);
            }
            Event::FolderPicked(path) => self.on_folder_picked(path),
            Event::Voice(input) => self.on_voice_input(input),
            Event::TabUpdated(id) => self.refresh_tab(id),
            #[cfg(target_os = "macos")]
            Event::TabProvisional(id) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.loading = true;
                    tab.document_ready = false;
                    tab.retry_url = None;
                    self.ui_dirty = true;
                }
            }
            Event::TabNavigating(id, uri) => {
                self.ui_dirty = true;
                let recovered = self.tab_mut(id).and_then(|tab| {
                    tab.loading = true;
                    tab.retry_url = None;
                    // WebKit reports this event on commit. WebView2 starts
                    // before commit, so wait for the new DOMContentLoaded.
                    tab.document_ready = cfg!(target_os = "macos");
                    #[cfg(target_os = "macos")]
                    tab.popup.take();
                    tab.navigating_to_blank = uri == "about:blank";
                    std::mem::take(&mut tab.crashed).then(|| tab.view.clone()).flatten()
                });
                if let Some(view) = recovered
                    && !self.minimized
                    && self.visible_tabs().contains(&id)
                {
                    view.set_visible(true);
                }
                self.on_tab_navigating_for_agent(id);
                // Until the new page says otherwise, assume the web's default white
                // (pages without a background are drawn on this color).
                if let Some(tab) = self.tab(id) {
                    self.set_tab_background(id, self.navigation_background(tab.space, &uri));
                }
                self.refresh_tab(id);
            }
            #[cfg(windows)]
            Event::TabDocumentReady(id) => {
                if let Some(tab) = self.tab_mut(id).filter(|t| t.loading) {
                    tab.document_ready = true;
                    self.wake_page_reads(id);
                }
            }
            Event::TabNavigationAborted(id) => {
                if let Some(tab) = self.tab_mut(id)
                    && tab.view.as_ref().is_some_and(|v| v.take_navigation_abort()) {
                    tab.loading = false;
                    tab.document_ready = false;
                    self.ui_dirty = true;
                    self.wake_page_reads(id);
                    self.drain_background();
                }
            }
            #[cfg(target_os = "macos")]
            Event::TabNavigationFailed(id, generation, url) => {
                let Some(tab) = self.tab_mut(id) else { return };
                let Some(view) = tab.view.as_ref().filter(|v| v.take_navigation_failure(generation)) else { return };
                let retry = if url.is_empty() { tab.url.clone() } else { url };
                if !view.has_committed_page() {
                    tab.url.clone_from(&retry);
                }
                tab.retry_url = Some(retry);
                tab.loading = false;
                tab.document_ready = false;
                tab.popup.take();
                self.ui_dirty = true;
                self.wake_page_reads(id);
                self.drain_background();
            }
            Event::TabLoaded(id) => {
                self.ui_dirty = true;
                if let Some(tab) = self.tab_mut(id) {
                    tab.retry_url = None;
                    tab.loading = false;
                    tab.document_ready = false;
                }
                self.on_tab_loaded_for_agent(id);
                self.drain_background();
                self.read_tab_background(id);
                // Engines without a favicon API (WebKit) ask the page for its icon instead.
                if let (Some(script), Some((key, view))) =
                    (platform::FAVICON_SCRIPT, self.tab(id).and_then(|t| Some((t.view_id?, t.view.clone()?))))
                {
                    view.eval_with_result(script, id, move |id, json| key.event(Event::TabFavicon(id, json)));
                }
                self.refresh_tab(id);
                if let Some(tab) = self.tab(id) {
                    self.apply_tab_interface_font(tab);
                }
                self.apply_tab_space_theme(id);
                if self.tab(id).is_some_and(|t| t.url == NEW_TAB_URL) {
                    self.editor.sent.remove(&format!("page{id}"));
                    self.sync_scenery();
                }
            }
            Event::TabBackground(id, css) => {
                if self.tab(id).is_some_and(|tab| !matches!(tab.url.as_str(), SETTINGS_URL | LIBRARY_URL | NEW_TAB_URL))
                    && let Some(color) = parse_rgb(&css)
                {
                    self.set_tab_background(id, color);
                }
            }
            Event::TabFavicon(id, json) => {
                let icon = serde_json::from_str::<String>(&json).unwrap_or_default();
                if let Some(tab) = self.tab_mut(id).filter(|t| t.favicon != icon) {
                    tab.favicon = icon;
                    let page = tab.page();
                    self.library.update_page(&page);
                    self.ui_dirty = true;
                }
            }
            Event::TabFramed(msg) => {
                if self.swap_pending.is_some_and(|nonce| msg == format!("{FRAME_MESSAGE}{nonce}")) {
                    self.finish_swap();
                }
            }
            Event::OpenInNewTab(url) => {
                self.open_tab(url, true, self.active);
            }
            #[cfg(windows)]
            Event::PopupRequested(opener, url, request) => self.open_native_popup(opener, url, request),
            #[cfg(target_os = "macos")]
            Event::PopupReady(opener, child, url, result) => self.adopt_native_popup(opener, child, url, result),
            Event::ProfileCleared(profile) => self.reload_profile_tabs(profile),
            // A click into the other side of a split makes that side the active tab.
            Event::TabFocused(id) => {
                self.activate_split_side(id);
                if cfg!(windows) {
                    self.on_tab_focused_for_agent(id);
                }
            }
            Event::TabUserInput(id) => self.on_user_in_tab(id),
            Event::TabCloseRequested(id) => self.close_tab(id),
            Event::TabFullscreenChanged(id) => self.on_fullscreen_changed(id),
            Event::TabSuspended(id, ok) => {
                let in_use = self.visible_tabs().contains(&id) || self.agent.holder(id).is_some();
                if let Some(tab) = self.tab_mut(id)
                    && tab.finish_suspend(ok, in_use)
                    && let Some(view) = &tab.view
                {
                    view.resume();
                }
                self.ui_dirty = true;
            }
            Event::TabCrashed(id) => self.tab_renderer_exited(id),
            Event::Command(cmd) => self.run(cmd),
            Event::CommandBarDeactivated => {
                // Ignore the deactivation we cause ourselves when closing it.
                if self.command_open && !self.editor.choosing && !self.host.command_bar_active() && !self.defer_split_menu_dismissal() {
                    self.close_command_bar(false);
                }
            }
            Event::Resize => self.on_resize(),
            Event::SplitResize(action) => self.resize_split(action),
        }
    }

    // ---------------------------------------------------------------- UI webviews

    fn surface_color(&self, surface: Surface) -> Rgb {
        match surface {
            Surface::Sidebar | Surface::SidebarToggle | Surface::Toolbar(_) => self.chrome_color(),
            Surface::CommandBar | Surface::AgentDock => self.space_surface().unwrap_or(self.palette.panel),
            Surface::Agent => self.chrome_color(),
        }
    }

    fn apply_interface_font(&self, view: &View) {
        let scale = f64::from(self.interface_font_scale) / 100.0;
        // A tab's navigation may finish in another document before this script runs.
        view.eval(&format!("if (location.href.startsWith({UI_ORIGIN:?})) document.documentElement.style.setProperty('--interface-font-scale', '{scale}')"));
    }

    fn apply_tab_interface_font(&self, tab: &Tab) {
        if matches!(tab.url.as_str(), NEW_TAB_URL | SETTINGS_URL | LIBRARY_URL)
            && let Some(view) = &tab.view
        {
            self.apply_interface_font(view);
        }
    }

    fn update_interface_font(&mut self, scale: u16) {
        if self.interface_font_scale == scale {
            return;
        }
        self.interface_font_scale = scale;
        for view in [&self.ui, &self.command].into_iter().chain(&self.toolbars).chain(&self.agent.views).flatten() {
            self.apply_interface_font(view);
        }
        for tab in &self.tabs {
            self.apply_tab_interface_font(tab);
        }
        self.send_settings();
        self.queue_session();
    }

    fn chrome_color(&self) -> Rgb {
        self.current_space().map_or(self.palette.strip, |s| self.palette.appearance_chrome(self.accent(s), self.appearance(s)))
    }

    fn space_surface(&self) -> Option<Rgb> {
        self.current_space().and_then(|space| self.palette.space_surface(self.accent(space)))
    }

    fn navigation_background(&self, space: SpaceId, url: &str) -> Rgb {
        if !url.starts_with(UI_ORIGIN) {
            return WHITE;
        }
        let color = self.spaces.iter().find(|s| s.id == space).map_or("", |s| self.accent(s));
        match url {
            NEW_TAB_URL => self.palette.space_page(color),
            SETTINGS_URL | LIBRARY_URL => self.palette.space_surface(color).unwrap_or(self.palette.page),
            _ => self.palette.page,
        }
    }

    fn apply_space_theme(&self, view: &View) {
        Self::apply_view_theme(view, self.space_surface(), None);
    }

    fn apply_view_theme(view: &View, surface: Option<Rgb>, page: Option<Rgb>) {
        let raised = surface.map(crate::theme::css_color).unwrap_or_default();
        let background = page.map(crate::theme::css_color).unwrap_or_default();
        view.eval(&format!("if (location.href.startsWith({UI_ORIGIN:?})) {{
            const root = document.documentElement;
            root.style.setProperty('--space-surface', {raised:?});
            root.style.setProperty('--space-page', {background:?});
            root.toggleAttribute('data-space-theme', {});
        }}", surface.is_some()));
    }

    fn apply_tab_space_theme(&mut self, id: TabId) {
        let Some(tab) = self.tab(id).filter(|tab| matches!(tab.url.as_str(), SETTINGS_URL | LIBRARY_URL | NEW_TAB_URL)) else { return };
        let background = self.navigation_background(tab.space, &tab.url);
        if let Some(view) = &tab.view {
            let surface = self.spaces.iter().find(|s| s.id == tab.space).and_then(|s| self.palette.space_surface(self.accent(s)));
            Self::apply_view_theme(view, surface, (tab.url == NEW_TAB_URL).then_some(background));
        }
        self.set_tab_background(id, background);
    }

    fn sync_space_theme(&mut self) {
        let color = self.space_surface();
        let mut hash = DefaultHasher::new();
        (self.space, color, self.palette.dark).hash(&mut hash);
        for s in &self.spaces { (s.id, &s.color, self.appearance(s)).hash(&mut hash); }
        let revision = hash.finish();
        if self.theme_sent == Some(revision) { return; }
        self.theme_sent = Some(revision);
        if self.current_space().is_none_or(|s| self.appearance(s).is_null()) && self.editor.frame.clear() {
            // Reset both the margins and the corner masks even when no pane moved.
            self.host.set_frame_scene(Vec::new());
            self.layout();
        } else {
            self.sync_scenery();
        }
        if let Some(view) = &self.command {
            view.set_background(color.unwrap_or(self.palette.panel));
            self.apply_space_theme(view);
        }
        for view in self.agent.views.iter().flatten() {
            self.apply_space_theme(view);
        }
        let visible = self.editor.space.map(|_| self.visible_tabs());
        let ids: Vec<_> = self.tabs.iter().filter(|tab| matches!(tab.url.as_str(), SETTINGS_URL | LIBRARY_URL | NEW_TAB_URL)
            && visible.as_ref().is_none_or(|ids| ids.contains(&tab.id)))
            .map(|tab| tab.id).collect();
        for id in ids {
            self.apply_tab_space_theme(id);
        }
    }

    fn create_ui_view(&self, surface: Surface) {
        if !self.env_ready {
            return;
        }
        if let Err(e) = self.host.create_ui_view(self.env_generation, surface, &self.ui_dir, self.surface_color(surface)) {
            fatal(&format!("Could not create the browser UI: {e}"));
        }
    }

    fn setup_ui(&mut self, surface: Surface, view: View) -> Result<(), String> {
        view.configure_ui(self.env_generation, surface, &self.ui_dir, self.surface_color(surface))?;
        view.navigate(surface.url())?;
        // They all stay visible (rendering) for good: hiding a webview drops its picture,
        // and showing it again flashes an empty frame.
        view.set_visible(true);
        match surface {
            Surface::Sidebar => {
                self.ui = Some(view);
                self.sidebar_size = (0, 0);
            }
            Surface::SidebarToggle => {
                self.sidebar_toggle = Some(view);
                self.sidebar_toggle_ready = false;
            }
            Surface::CommandBar => {
                self.command = Some(view);
                self.command_bounds = Rect::default();
            }
            Surface::Toolbar(pane) => {
                self.toolbars[pane] = Some(view);
                self.toolbar_bounds[pane] = Rect::default();
            }
            Surface::Agent | Surface::AgentDock => {
                let i = usize::from(surface == Surface::AgentDock);
                self.agent.views[i] = Some(view);
                self.agent.bounds[i] = Rect::default();
            }
        }
        self.layout();
        Ok(())
    }

    fn recover_ui_renderer(&mut self, surface: Surface) {
        if surface == Surface::CommandBar {
            self.close_command_bar(false);
        }
        let views = [
            &self.ui, &self.sidebar_toggle, &self.command, &self.toolbars[0], &self.toolbars[1],
            &self.agent.views[0], &self.agent.views[1],
        ];
        if let Some(view) = UI_SURFACES.iter().zip(views).find_map(|(s, v)| (*s == surface).then_some(v.as_ref()).flatten()) {
            view.reload();
        }
    }

    #[cfg(windows)]
    fn recover_browser_process(&mut self) {
        log("WebView2 browser process exited; rebuilding browser views");
        self.env_ready = false;
        self.performance.pending.clear();
        self.host.kill_timer(performance::TIMER_BACKGROUND);
        self.env_generation += 1;
        self.finish_swap();
        for outgoing in self.closing.drain(..) {
            outgoing.view.close();
        }
        self.reset_ui();
        self.close_ui();
        for tab in &mut self.tabs {
            let suspended = tab.suspended || (tab.view.is_none() && !tab.creating && !tab.loading);
            if let Some(view) = tab.view.take() {
                view.close();
                tab.crashed = false;
            }
            tab.reset_view();
            tab.suspended = suspended;
        }
        self.set_fullscreen(false);
        if let Err(e) = platform::start_environment(self.env_generation) {
            fatal(&e);
        }
    }

    fn on_ui_message(&mut self, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            log(&format!("bad UI message: {raw}"));
            return;
        };
        let id = msg["id"].as_u64().map(|v| v as TabId);
        match msg["cmd"].as_str().unwrap_or_default() {
            "ready" => {
                self.ui_ready = true;
                self.editor.sent.remove("sidebar");
                self.theme_sent = None;
                if let Some(view) = &self.ui { self.apply_interface_font(view); }
                self.sidebar_width_sent = None;
                self.layout_sidebar_view(self.sidebar_rect());
                self.ui_dirty = true;
                self.sidebar_sent = Value::Null;
            }
            "frameScene" => self.update_frame_scene(&msg),
            "displayMode" => {
                if let Some(dark) = msg["dark"].as_bool() && self.palette.dark != dark {
                    self.palette = Palette::new(dark);
                    self.ui_dirty = true;
                    self.layout();
                }
            }
            "openAppearance" => self.open_command_bar(CommandMode::Appearance),
            "openCommandBar" => self.run(Command::EditAddress),
            // The sidebar's "Search tabs or ask" box.
            "search" => self.run(Command::NewTab),
            "askAboutTab" => {
                if let Some(id) = id {
                    self.ask_about_tab(id);
                }
            }
            "agentSite" => {
                if let Some(id) = id {
                    self.set_tab_site(id, msg["level"].as_str().and_then(crate::agent::policy::Level::from_name));
                }
            }
            "navigate" => {
                if let Some(url) = msg["url"].as_str() {
                    self.navigate_active(url.to_string());
                }
            }
            "back" => self.run(Command::Back),
            "forward" => self.run(Command::Forward),
            "reload" => self.run(Command::Reload),
            "stop" => self.stop_active(),
            "newTab" => self.run(Command::NewTab),
            "reopenTab" => self.run(Command::ReopenClosedTab),
            "closeTab" => {
                if let Some(id) = id {
                    self.close_tab(id);
                }
            }
            "activate" => {
                if let Some(id) = id {
                    self.activate(id);
                    self.focus_content();
                }
            }
            "moveTab" => {
                if let (Some(id), Some(to)) = (id, msg["to"].as_u64()) {
                    // The sidebar moved the row during the drag. Confirm the final order even
                    // if the drop leaves the host's order unchanged.
                    self.sidebar_sent = Value::Null;
                    self.ui_dirty = true;
                    let pinned = msg["pinned"].as_bool();
                    match msg.get("group") {
                        Some(Value::String(group)) => self.move_tab_in_group(id, to as usize, pinned, Some(Some(group.clone()))),
                        Some(Value::Null) => self.move_tab_in_group(id, to as usize, pinned, Some(None)),
                        None => self.move_tab(id, to as usize, pinned),
                        _ => {}
                    }
                }
            }
            "createTabGroup" | "setTabGroup" | "renameTabGroup" | "deleteTabGroup" | "setTabGroupCollapsed" => self.on_tab_group_message(&msg),
            "tabColor" => {
                let color = match msg.get("color") {
                    Some(Value::String(color)) => {
                        let Some(color) = pastel_color(color) else { return };
                        Some(color.to_string())
                    }
                    Some(Value::Null) => None,
                    _ => return,
                };
                if let Some(tab) = id.and_then(|id| self.tab_mut(id)) {
                    tab.color = color;
                    self.ui_dirty = true;
                }
            }
            "pin" | "unpin" => {
                if let Some(id) = id {
                    let pin = msg["cmd"] == "pin";
                    self.move_tab(id, if pin { usize::MAX } else { 0 }, Some(pin));
                }
            }
            "resetPin" => {
                let target = id.and_then(|id| self.tab(id)).and_then(|t| Some((t.view.clone()?, t.pin.clone()?)));
                if let Some((view, pin)) = target {
                    let _ = view.navigate(&pin.url);
                }
            }
            "setPinHere" => {
                if let Some(tab) = id.and_then(|id| self.tab_mut(id)).filter(|t| t.pin.is_some()) {
                    tab.pin = Some(tab.page());
                    self.ui_dirty = true;
                }
            }
            "splitWith" => {
                if let Some(id) = id {
                    self.split_with(id);
                }
            }
            "previewSplit" => {
                if let (Some(id), Some(side)) = (id, SplitSide::parse(&msg["side"]))
                    && self.tab(id).is_some_and(|t| t.space == self.space && t.owner.is_none())
                {
                    self.open_command_bar(CommandMode::SplitPreview(id, side));
                }
            }
            "pickSplitTab" => {
                if let Some(id) = id.filter(|&id| self.tab(id).is_some_and(|t| t.space == self.space && t.owner.is_none())) {
                    self.open_command_bar(CommandMode::Split(id));
                }
            }
            "separate" => self.separate(),
            "toggleSplit" => self.run(Command::ToggleSplit),
            "clearToday" => self.clear_today(),
            "toggleBookmark" => self.run(Command::ToggleBookmark),
            "openArchive" => self.open_command_bar(CommandMode::Archive),
            "openLibrary" => self.open_library(),
            "openBrowserSettings" => self.run(Command::Settings),
            "openUpdates" => self.open_command_bar(CommandMode::Updates { confirm: msg["confirm"] == true }),
            "downloadUpdate" => self.on_update_command("downloadUpdate"),
            "switchSpace" => {
                if let Some(space) = msg["space"].as_u64().and_then(|space| SpaceId::try_from(space).ok()) {
                    if let Some(from) = msg["from"].as_u64() {
                        let adjacent = self.spaces.iter().position(|s| s.id == self.space).zip(self.spaces.iter().position(|s| s.id == space))
                            .is_some_and(|(from, to)| from.abs_diff(to) == 1);
                        if from != u64::from(self.space) || !adjacent {
                            if let Some(view) = &self.ui {
                                view.post_json(r#"{"type":"spaceSwipeRejected"}"#);
                            }
                            return;
                        }
                    }
                    self.switch_space(space);
                }
            }
            "newSpace" => {
                let n = self.spaces.len();
                let space = self.add_space(format!("Space {}", n + 1), SPACE_COLORS[n % SPACE_COLORS.len()].into());
                self.switch_space(space);
            }
            "renameSpace" => {
                let name: String = msg["name"].as_str().unwrap_or_default().trim().chars().take(MAX_SPACE_NAME).collect();
                let space = msg["space"].as_u64().map(|s| s as SpaceId);
                if let Some(sp) = space.and_then(|s| self.space_mut(s)).filter(|_| !name.is_empty()) {
                    sp.name = name;
                    self.send_settings();
                    self.library_changed("passwords");
                    self.ui_dirty = true;
                }
            }
            "spaceColor" => {
                if let (Some(space), Some(color)) = (msg["space"].as_u64(), msg["color"].as_str()) {
                    self.set_space_color(space as SpaceId, color);
                }
            }
            "requestDeleteSpace" => {
                if let Some(space) = msg["space"].as_u64().and_then(|n| SpaceId::try_from(n).ok()) {
                    self.open_command_bar(CommandMode::DeleteSpace(space));
                }
            }
            "moveToSpace" => {
                if let (Some(id), Some(space)) = (id, msg["space"].as_u64()) {
                    self.move_to_space(id, space as SpaceId);
                }
            }
            "toggleMute" => {
                if let Some(view) = id.and_then(|id| self.tab(id)).and_then(|t| t.view.as_ref()) {
                    view.toggle_mute();
                }
            }
            // An agent tab's menu: keep it among today's tabs, or stop the task it belongs to.
            "keepTab" => {
                if let Some(id) = id {
                    self.keep_tab(id);
                }
            }
            "stopTask" => {
                if let Some(task) = msg["task"].as_u64() {
                    self.stop_task(task, "Stopped.");
                }
            }
            "focusContent" => self.focus_content(),
            "toggleSidebar" => self.run(Command::ToggleSidebar),
            "sidebarWidth" => {
                if let Some(w) = msg["width"].as_f64() {
                    let width = (w as i32).clamp(SIDEBAR_MIN_DIP, SIDEBAR_MAX_DIP);
                    if width != self.sidebar_width_dip {
                        #[cfg(windows)]
                        if self.sidebar_docked && width < self.sidebar_width_dip {
                            self.cover_page_resize_edge();
                        }
                        self.sidebar_width_dip = width;
                        self.layout();
                    }
                }
            }
            "minimize" => self.window_action(WindowAction::Minimize),
            "maximize" => self.window_action(if self.maximized { WindowAction::Restore } else { WindowAction::Maximize }),
            "close" => self.window_action(WindowAction::Close),
            // Start the native window move from the cursor.
            "dragWindow" => self.window_action(WindowAction::Drag),
            "reloadUi" => self.reload_ui(),
            // Profiles (16): the tab menu's Open in profile, the space menu's default, Profiles.
            "openInProfile" | "newProfile" | "renameProfile" | "profileColor" | "clearProfile" | "deleteProfile" | "spaceProfile" => {
                self.on_profile_message(&msg)
            }
            other => log(&format!("unknown UI command: {other}")),
        }
    }

    /// Ctrl+Shift+F5 in any of the UI pages: load them all again from `ui/`.
    fn reload_ui(&mut self) {
        self.reset_ui();
        for view in [&self.ui, &self.sidebar_toggle, &self.command].into_iter().chain(&self.toolbars).chain(&self.agent.views).flatten() {
            view.reload();
        }
    }

    fn reset_ui(&mut self) {
        self.close_command_bar(false);
        self.ui_ready = false;
        self.sidebar_toggle_ready = false;
        self.command_ready = false;
        self.toolbar_ready = [false; 2];
        self.agent.ready = [false; 2];
    }

    fn close_ui(&mut self) {
        for slot in [&mut self.ui, &mut self.sidebar_toggle, &mut self.command].into_iter().chain(&mut self.toolbars).chain(&mut self.agent.views) {
            if let Some(view) = slot.take() {
                view.close();
            }
        }
    }

    // ---------------------------------------------------------------- card toolbars

    /// A message from the toolbar of card pane `pane`. Its buttons act on the tab in that
    /// card, which becomes the active tab first (in split view it may be the other side).
    fn on_toolbar_message(&mut self, pane: usize, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            log(&format!("bad toolbar message: {raw}"));
            return;
        };
        let command = match msg["cmd"].as_str().unwrap_or_default() {
            "ready" => {
                self.toolbar_ready[pane] = true;
                self.editor.sent.remove(&format!("toolbar{pane}"));
                self.theme_sent = None;
                if let Some(view) = &self.toolbars[pane] { self.apply_interface_font(view); }
                self.toolbar_sent[pane].clear();
                self.ui_dirty = true;
                return;
            }
            // Its empty space is title bar too (see the sidebar's "dragWindow").
            "dragWindow" => return self.window_action(WindowAction::Drag),
            "maximize" => {
                return self.window_action(if self.maximized { WindowAction::Restore } else { WindowAction::Maximize });
            }
            "reloadUi" => return self.reload_ui(),
            "toggleAgent" => return self.toggle_agent(),
            "pageItem" => {
                self.activate_pane(pane);
                if let Some(id) = self.pane_tab(pane) {
                    self.open_page_item(id);
                }
                return;
            }
            "pickSplitTab" => {
                if let Some(id) = self.pane_tab(pane).filter(|id| self.visible_tabs().contains(id)) {
                    let current = self.command_open.then_some(self.command_mode).or(self.command_pending);
                    if let Some(CommandMode::SplitSide { source, .. }) = current {
                        self.close_command_bar(source == id);
                        if source == id {
                            return;
                        }
                    }
                    let from_right_dip = msg["fromRight"].as_i64().and_then(|x| i32::try_from(x).ok())
                        .unwrap_or_default().clamp(0, self.host.client_rect().width().max(0));
                    let keyboard = msg["keyboard"] == true;
                    self.open_command_bar(CommandMode::SplitSide { source: id, from_right_dip, keyboard });
                }
                return;
            }
            "minimize" => return self.window_action(WindowAction::Minimize),
            "close" => return self.window_action(WindowAction::Close),
            "back" => Command::Back,
            "forward" => Command::Forward,
            "reload" => Command::Reload,
            "openCommandBar" => Command::EditAddress,
            "toggleBookmark" => Command::ToggleBookmark,
            "stop" => {
                self.activate_pane(pane);
                self.stop_active();
                return;
            }
            other => {
                log(&format!("unknown toolbar command: {other}"));
                return;
            }
        };
        self.activate_pane(pane);
        self.run(command);
    }

    /// The tab whose page is in card pane `pane`. For the second pane that's the right side
    /// of the split even while the split isn't on screen, so its toolbar is up to date (and
    /// drawn) by the time the split shows again.
    fn pane_tab(&self, pane: usize) -> Option<TabId> {
        if let Some((source, _)) = self.split_preview() {
            return (self.pane_index(source) == pane).then_some(source);
        }
        match (pane, self.split_shown()) {
            (0, Some(s)) => Some(s.left),
            (0, None) => self.active,
            _ => self.split.map(|s| s.right),
        }
    }

    /// Make the tab in card pane `pane` the active one (only changes anything in split view).
    fn activate_pane(&mut self, pane: usize) {
        if let Some(id) = self.pane_tab(pane) {
            self.activate_split_side(id);
        }
    }

    /// In split view, make the side `id` is on the active tab.
    fn activate_split_side(&mut self, id: TabId) {
        if !self.fullscreen && self.split_preview().is_none() && self.active != Some(id) && self.split_shown().is_some_and(|s| s.has(id)) {
            self.set_fullscreen(false);
            self.active = Some(id);
            self.remember_active();
            self.update_window_title();
            self.ui_dirty = true;
        }
    }

    /// Send card pane `pane`'s toolbar the state of the tab in it, if that changed.
    fn flush_toolbar(&mut self, pane: usize) {
        if !self.toolbar_ready[pane] {
            return;
        }
        let Some(view) = &self.toolbars[pane] else { return };
        let tab = self.pane_tab(pane).and_then(|id| self.tab(id));
        let preview = self.split_preview().is_some();
        let start_inset = self.toolbar_start_inset(pane);
        let state = json!({
            "type": "state",
            "tab": tab.map(|t| json!({
                "url": if t.url == NEW_TAB_URL { "" } else { t.url.as_str() },
                "loading": t.loading,
                "error": t.view_error(),
                "canBack": t.can_back,
                "canForward": t.can_forward,
                "newTab": t.url == NEW_TAB_URL || t.url.is_empty(),
            })),
            "bookmarked": tab.is_some_and(|t| self.library.is_bookmarked(&t.url)),
            // The other card of a split on screen.
            "inactive": !preview && self.split_shown().is_some() && tab.map(|t| t.id) != self.active,
            "color": self.current_space().map_or("", |s| self.accent(s)),
            "chromeColor": crate::theme::css_color(self.chrome_color()),
            "surfaceColor": self.space_surface().map(crate::theme::css_color),
            // The first card leaves room for the fixed toggle and the native macOS controls.
            "sidebarButton": start_inset > 0,
            "sidebarInset": start_inset,
            "windowButtons": pane == self.last_pane() && !self.agent.open,
            "placeholder": preview && tab.is_none(),
            "splitMenu": self.command_shown && matches!(self.command_mode, CommandMode::SplitSide { source, .. } if tab.is_some_and(|t| t.id == source)),
            "agentButton": pane == self.last_pane() && !self.agent.open,
            "agent": self.agent_button_state(),
            // The agent is working in this card's tab.
            "running": tab.is_some_and(|t| self.agent.working_in(t.id).is_some()),
            "split": self.split_shown().is_some(),
            // The page button: {label} on pages a site skill knows (page_kind.rs).
            "pageItem": tab.map_or(Value::Null, |t| self.page_button(t.id)),
            "maximized": self.maximized,
        })
        .to_string();
        if state != self.toolbar_sent[pane] {
            view.post_json(&state);
            self.toolbar_sent[pane] = state;
        }
    }

    // ---------------------------------------------------------------- command bar

    fn on_command_message(&mut self, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            log(&format!("bad command bar message: {raw}"));
            return;
        };
        let cmd = msg["cmd"].as_str().unwrap_or_default();
        // Double Enter or a delayed click must not fire a second action
        // against the next active tab after the bar has already closed.
        if !self.command_open && matches!(cmd, "submit" | "switchTab" | "restore" | "runAction" | "ask") {
            return;
        }
        if self.command_mode == CommandMode::Appearance && !matches!(cmd, "ready" | "present" | "height" | "close") {
            if self.command_shown && let Err(text) = self.editor_message(cmd, &msg) && let Some(view) = &self.command {
                view.post_json(&json!({"type":"appearanceError","text":text,"token":self.editor.token,"cmd":cmd,"presets":self.editor.presets}).to_string());
            }
            return;
        }
        if self.command_mode.is_dialog() && !matches!(cmd, "ready" | "height" | "present" | "close") {
            if !self.command_shown {
                return;
            }
            match self.command_mode {
                CommandMode::DeleteSpace(id) if cmd == "confirmDeleteSpace" && msg["space"] == id => {
                    self.close_command_bar(false);
                    self.delete_space(id);
                    self.focus_content();
                }
                CommandMode::Updates { .. } if matches!(cmd, "checkUpdate" | "downloadUpdate" | "restartForUpdate") => {
                    self.on_update_command(cmd);
                }
                _ => {}
            }
            return;
        }
        if self.command_mode.is_split_picker()
            && !matches!(cmd, "ready" | "present" | "height" | "close" | "splitWith" | "separateSplit" | "chooseSplitSide")
        {
            return;
        }
        match cmd {
            "ready" => {
                self.command_ready = true;
                if let Some(view) = &self.command {
                    self.apply_interface_font(view);
                    self.apply_space_theme(view);
                }
                self.voice_page_ready(crate::voice::Target::CommandBar);
                if let Some(mode) = self.command_pending.take() {
                    self.open_command_bar(mode);
                }
            }
            // Typed text: answer with matching bookmarks and history (or archived tabs).
            "query" => {
                if !self.command_open {
                    return;
                }
                let text = msg["text"].as_str().unwrap_or_default();
                let reply = json!({
                    "type": "suggestions",
                    "seq": msg["seq"],
                    "items": self.suggestions(self.command_mode, text),
                });
                if let Some(view) = &self.command {
                    view.post_json(&reply.to_string());
                }
            }
            "restore" => {
                let Some(url) = msg["url"].as_str().map(str::to_string) else { return };
                self.close_command_bar(false);
                self.library.unarchive(&url);
                self.open_tab(url, true, None);
            }
            // The page has drawn what it was opened with: reveal it.
            "present" => {
                if let Some(h) = msg["height"].as_f64() {
                    self.command_height_dip = (h.ceil() as i32).clamp(COMMAND_MIN_HEIGHT_DIP, COMMAND_MAX_HEIGHT_DIP);
                }
                self.show_command_bar();
            }
            "height" => {
                if let Some(h) = msg["height"].as_f64() {
                    self.command_height_dip = (h.ceil() as i32).clamp(COMMAND_MIN_HEIGHT_DIP, COMMAND_MAX_HEIGHT_DIP);
                    self.place_command_bar();
                }
            }
            "submit" => {
                let Some(url) = msg["url"].as_str().map(str::to_string) else { return };
                self.close_command_bar(false);
                if msg["newTab"].as_bool().unwrap_or(false) || self.active.is_none() {
                    self.open_tab(url, true, None);
                } else {
                    self.navigate_active(url);
                }
            }
            "switchTab" => {
                self.close_command_bar(false);
                if let Some(id) = msg["id"].as_u64().and_then(|n| TabId::try_from(n).ok())
                    .filter(|&id| self.tab(id).is_some_and(|t| t.space == self.space && t.owner.is_none()))
                {
                    self.activate(id);
                }
                self.focus_content();
            }
            "chooseSplitSide" => {
                let CommandMode::SplitSide { source, .. } = self.command_mode else { return };
                if !self.command_open || msg["source"].as_u64() != Some(u64::from(source)) {
                    return;
                }
                let Some(side) = SplitSide::parse(&msg["side"]) else { return };
                if self.visible_tabs().contains(&source) {
                    self.open_command_bar(CommandMode::SplitPreview(source, side));
                } else {
                    self.close_command_bar(true);
                }
            }
            "splitWith" | "separateSplit" => {
                let (source, side) = match self.command_mode {
                    CommandMode::Split(source) | CommandMode::SplitSide { source, .. } => (source, None),
                    CommandMode::SplitPreview(source, side) => (source, Some(side)),
                    _ => return,
                };
                if !self.command_open || msg["source"].as_u64() != Some(u64::from(source)) {
                    return;
                }
                let target = msg["id"].as_u64().and_then(|id| TabId::try_from(id).ok())
                    .filter(|&id| self.split_targets(source, side.is_none()).iter().any(|tab| tab.id == id));
                let mode = self.command_mode;
                self.close_command_bar(false);
                if cmd == "separateSplit" {
                    if side.is_none() && self.split.is_some_and(|split| split.has(source))
                        && self.tab(source).is_some_and(|tab| tab.space == self.space)
                    {
                        self.activate(source);
                        self.separate();
                        return;
                    }
                } else if let Some(target) = target {
                    match mode {
                        CommandMode::Split(_) | CommandMode::SplitPreview(_, SplitSide::Right) => self.split_tabs(source, target),
                        CommandMode::SplitPreview(_, SplitSide::Left) => self.show_tab_pair(target, source, source),
                        _ => self.focus_content(),
                    }
                    return;
                }
                self.focus_content();
            }
            "ask" => {
                let text = msg["text"].as_str().unwrap_or_default().to_string();
                self.close_command_bar(false);
                // "Run in the background": a task of its own that leaves the screen alone.
                let background = msg["background"].as_bool().unwrap_or(false);
                self.ask_from_command_bar(&text, context::Context::mentions(&msg["mentions"]), background);
            }
            // The composer's / and @ menus (ui/composer.js).
            "composerItems" | "promptUsed" => {
                if let Some(reply) = self.on_composer_message(&msg) {
                    if let Some(view) = &self.command {
                        view.post_json(&reply.to_string());
                    }
                }
            }
            "runAction" => {
                let name = msg["name"].as_str().unwrap_or_default().to_string();
                self.close_command_bar(true);
                self.run_palette_action(&name);
            }
            "close" if self.command_open && self.command_mode.is_dialog() => {
                self.close_command_bar(false);
                if let Some(ui) = &self.ui {
                    ui.focus();
                    ui.post_json(r#"{"type":"dialogClosed"}"#);
                }
            }
            "close" => self.close_command_bar(true),
            "voice" | "voiceEdit" | "voiceEscape" | "openSettings" => self.on_voice_message(crate::voice::Target::CommandBar, &msg),
            other => log(&format!("unknown command bar command: {other}")),
        }
    }

    /// Open the command bar, archive, or split picker. The bar appears after "present".
    fn open_command_bar(&mut self, mode: CommandMode) {
        self.cancel_split_menu_dismissal();
        if self.split_preview().is_some() || self.editor.space.is_some() {
            self.close_command_bar(false);
        }
        if !self.command_ready {
            self.command_pending = Some(mode);
            return;
        }
        if self.fullscreen {
            self.set_fullscreen(false);
        }
        let Some(view) = self.command.clone() else { return };
        if mode.is_dialog() || mode == CommandMode::Appearance {
            let message = match mode {
                CommandMode::Appearance => self.open_editor(),
                CommandMode::DeleteSpace(id) => {
                    let Some(space) = self.spaces.iter().find(|s| s.id == id && self.spaces.len() > 1) else { return };
                    json!({ "type": "open", "mode": mode.name(), "space": { "id": id, "name": space.name } })
                }
                CommandMode::Updates { confirm } => {
                    json!({ "type": "open", "mode": mode.name(), "update": self.updater.snapshot(), "confirm": confirm })
                }
                _ => unreachable!(),
            };
            self.voice_gone(crate::voice::Target::CommandBar);
            self.command_open = true;
            self.command_mode = mode;
            self.place_command_bar();
            view.post_json(&message.to_string());
            self.host.set_timer(TIMER_PRESENT, PRESENT_TIMEOUT_MS);
            return;
        }
        let split_source = match mode {
            CommandMode::Split(source) | CommandMode::SplitSide { source, .. } | CommandMode::SplitPreview(source, _) => Some(source),
            _ => None,
        };
        if let Some(source) = split_source {
            if self.tab(source).is_none_or(|tab| tab.space != self.space) {
                return;
            }
            self.voice_gone(crate::voice::Target::CommandBar);
            let preview = matches!(mode, CommandMode::SplitPreview(..));
            let show_source = preview && !self.visible_tabs().contains(&source);
            let choose_side = matches!(mode, CommandMode::SplitSide { .. });
            let tabs: Vec<_> = if choose_side { Vec::new() } else {
                self.split_targets(source, !preview).into_iter().map(|tab| {
                    let title = if tab.url == NEW_TAB_URL { "New tab" } else { tab.title.as_str() };
                    let url = if tab.url == NEW_TAB_URL { "" } else { tab.url.as_str() };
                    json!({ "id": tab.id, "title": title, "url": url, "favicon": tab.display_favicon() })
                }).collect()
            };
            self.command_mode = mode;
            self.command_open = true;
            view.post_json(&json!({
                "type": "open", "mode": mode.name(), "active": source, "tabs": tabs, "splitPreview": preview,
                "keyboard": matches!(mode, CommandMode::SplitSide { keyboard: true, .. }),
                "canSeparate": !preview && self.split.is_some_and(|split| split.has(source)),
            }).to_string());
            if preview {
                self.split_drag = None;
                if show_source {
                    self.ensure_webview(source);
                }
                self.layout();
                if show_source && !self.minimized
                    && let Some(view) = self.tab(source).filter(|tab| !tab.crashed).and_then(|tab| tab.view.as_ref())
                {
                    view.set_visible(true);
                    view.set_memory_target(true);
                }
                self.ui_dirty = true;
            } else {
                self.place_command_bar();
            }
            self.host.set_timer(TIMER_PRESENT, PRESENT_TIMEOUT_MS);
            return;
        }
        let text = match self.active.and_then(|id| self.tab(id)) {
            Some(t) if mode == CommandMode::Current && t.url != NEW_TAB_URL => t.url.clone(),
            _ => String::new(),
        };
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .filter(|t| t.space == self.space && t.owner.is_none() && t.url != NEW_TAB_URL)
            .map(|t| {
                json!({
                    "id": t.id, "title": t.title, "url": t.url, "favicon": t.display_favicon(),
                })
            })
            .collect();
        self.command_mode = mode;
        let message = json!({
            "type": "open",
            "mode": mode.name(),
            "text": text,
            "active": self.active,
            "tabs": tabs,
            "prewarm": self.prewarm_search(),
            "suggestions": self.suggestions(mode, if mode == CommandMode::Current { "" } else { &text }),
            "actions": tools::palette(),
        });
        view.post_json(&message.to_string());
        self.command_open = true;
        self.host.set_timer(TIMER_PRESENT, PRESENT_TIMEOUT_MS);
    }

    fn show_command_bar(&mut self) {
        self.host.kill_timer(TIMER_PRESENT);
        if !self.command_open || self.minimized {
            return;
        }
        let first = !self.command_shown;
        self.command_shown = true;
        self.place_command_bar();
        if first {
            self.host.show_command_window();
            self.ui_dirty = true;
        }
        if let Some(c) = &self.command {
            c.focus();
        }
    }

    fn close_command_bar(&mut self, focus_page: bool) {
        self.command_pending = None;
        self.host.kill_timer(TIMER_PRESENT);
        self.cancel_split_menu_dismissal();
        if !self.command_open {
            return;
        }
        let preview = self.split_preview();
        self.command_open = false;
        self.end_editor();
        self.voice_gone(crate::voice::Target::CommandBar);
        if self.command_shown {
            self.command_shown = false;
            self.host.hide_command_window();
            self.place_command_bar();
            self.host.command_window_hidden();
            self.ui_dirty = true;
        }
        if let Some((source, _)) = preview {
            self.layout();
            if !self.visible_tabs().contains(&source)
                && let Some(view) = self.tab(source).and_then(|tab| tab.view.as_ref())
            {
                if self.agent.holder(source).is_some() {
                    view.set_bounds(self.park_bounds(source));
                } else {
                    view.set_visible(false);
                    view.set_memory_target(false);
                }
            }
            self.ui_dirty = true;
        }
        // Reset it while nobody can see it, ready for next time.
        if let Some(view) = &self.command {
            view.post_json(r#"{"type":"closed"}"#);
        }
        if focus_page {
            self.focus_content();
        }
    }

    fn defer_split_menu_dismissal(&mut self) -> bool {
        if !self.command_shown || !matches!(self.command_mode, CommandMode::SplitSide { .. }) || !self.host.window_active() {
            return false;
        }
        // Native focus can move on mouse-down, before the toolbar can send the click that
        // toggles the menu. Keep the menu open through that press and the webview's click.
        if self.split_menu_dismiss_at.is_none() {
            self.split_menu_dismiss_at = Some(Instant::now() + SPLIT_MENU_CLICK_GRACE);
            self.host.set_timer(TIMER_SPLIT_MENU_DISMISS, SPLIT_MENU_DISMISS_TICK_MS);
        }
        true
    }

    fn cancel_split_menu_dismissal(&mut self) {
        if self.split_menu_dismiss_at.take().is_some() {
            self.host.kill_timer(TIMER_SPLIT_MENU_DISMISS);
        }
    }

    fn split_menu_dismiss_tick(&mut self) {
        let Some(deadline) = self.split_menu_dismiss_at else { return };
        let now = Instant::now();
        if self.host.command_bar_active() {
            self.cancel_split_menu_dismissal();
        } else if !self.host.window_active() {
            self.close_command_bar(false);
        } else if self.host.left_button_down() {
            self.split_menu_dismiss_at = Some(now + SPLIT_MENU_CLICK_GRACE);
        } else if now >= deadline {
            self.close_command_bar(false);
        }
    }

    fn suggestions(&self, mode: CommandMode, text: &str) -> Vec<Value> {
        let item = |kind: &str, p: &Page, at: u64| json!({ "kind": kind, "url": p.url, "title": p.title, "favicon": p.favicon, "at": at });
        if mode != CommandMode::Archive && text.trim().is_empty() {
            // Nothing typed: a few bookmarks, then the pages visited last.
            let bookmarks = self.library.bookmarks.iter().take(COMMAND_SUGGESTIONS / 2).map(|p| item("bookmark", p, 0));
            let visits = self.library.recent_unbookmarked(COMMAND_SUGGESTIONS / 2).into_iter();
            return bookmarks.chain(visits.map(|v| item("history", &v.page, v.last))).collect();
        }
        let found = match mode {
            CommandMode::Archive => self.library.search_archive(text, ARCHIVE_RESULTS),
            _ => self.performance.suggestions.search(&self.library, text, now_secs(), COMMAND_SUGGESTIONS),
        };
        found.iter().map(|s| item(s.kind.name(), &s.page, s.at)).collect()
    }

    /// Where the command bar goes: centered over the page card. While closed it waits out of
    /// sight at the same size, still rendering.
    fn place_command_bar(&mut self) {
        let (frame, bounds) = if self.command_mode == CommandMode::Appearance {
            centered_popup_rects(self.host.client_rect(), 440, 600, 600, |dip| self.host.scale(dip))
        } else if self.command_mode.is_dialog() {
            centered_popup_rects(self.host.client_rect(), 400, self.command_height_dip, 480, |dip| self.host.scale(dip))
        } else if let Some((source, _)) = self.split_preview() {
            let pane = 1 - self.pane_index(source);
            let mut card = self.pane_rects()[pane];
            card.top += self.toolbar_height().min(card.height());
            centered_popup_rects(card, 520, self.command_height_dip, 480, |dip| self.host.scale(dip))
        } else if let CommandMode::SplitSide { source, from_right_dip, .. } = self.command_mode {
            let card = self.pane_rects()[self.pane_index(source)];
            split_menu_rects(card, self.host.scale(from_right_dip), self.command_height_dip, |dip| self.host.scale(dip))
        } else {
            let split_picker = matches!(self.command_mode, CommandMode::Split(_));
            command_bar_rects(self.content_rect(), self.command_height_dip, split_picker, |dip| self.host.scale(dip))
        };
        self.host.place_command_bar(frame, self.command_shown, self.command_mode.is_dialog());
        if bounds != self.command_bounds {
            if let Some(c) = &self.command {
                self.command_bounds = bounds;
                c.set_bounds(bounds);
            }
        }
    }

    /// Send sidebar and toolbar updates at most once per batch of events.
    fn flush_ui_state(&mut self) {
        self.flush_agent();
        self.flush_voice();
        self.prune_profiles();
        if !self.ui_dirty {
            return;
        }
        if self.command_open && let CommandMode::DeleteSpace(id) = self.command_mode
            && (self.spaces.len() < 2 || !self.spaces.iter().any(|s| s.id == id))
        {
            self.close_command_bar(false);
        }
        if self.editor.space.is_some_and(|id| id != self.space || self.current_space().is_none()) { self.close_command_bar(false); }
        self.ui_dirty = false;
        self.sync_space_theme();
        for pane in 0..2 {
            self.flush_toolbar(pane);
        }
        if !self.ui_ready {
            return;
        }
        let Some(view) = &self.ui else { return };
        let now = now_secs();
        // The current space only: pinned tabs, then today tabs; its agent tabs on their own.
        let tab_update = |t: &Tab, previous: Option<&Value>| {
            let side = self.split.filter(|s| s.has(t.id)).map(|s| if s.left == t.id { "left" } else { "right" });
            let strings = [
                ("title", Some(t.view_error().unwrap_or(&t.title))),
                ("url", Some(if t.url == NEW_TAB_URL { "" } else { t.url.as_str() })),
                ("favicon", Some(t.display_favicon())),
                ("group", t.group.as_deref()),
                ("color", t.color.as_deref()),
                ("split", side),
            ];
            let flags = [
                ("loading", t.loading),
                ("canBack", t.can_back),
                ("canForward", t.can_forward),
                ("suspended", t.suspended && t.pin.is_none()),
                ("crashed", t.crashed),
                ("audible", t.audible),
                ("muted", t.muted),
                ("newTab", t.url == NEW_TAB_URL || t.url.is_empty()),
                ("pinned", t.pin.is_some()),
                ("unloaded", t.unloaded()),
                // A pinned tab that has wandered off its own page.
                ("awayFromPin", t.pin.as_ref().is_some_and(|p| p.url != t.url)),
            ];
            let extra = [
                // An agent tab's task (the tab menu's "Stop task").
                ("task", json!(t.owner)),
                // The agent is working in it, or waiting for the user there.
                ("agent", self.agent_tab_marker(t.id)),
                // What the agent may do on its site (the tab menu's "Agent on this site").
                ("agentSite", self.tab_site_level(&t.url)),
                // Its profile's badge (16), null in the main profile.
                ("profile", self.profiles.badge(t.profile)),
                // How close an unpinned tab is to being archived (0 to 1), so it can fade.
                ("aging", json!(if t.pin.is_some() || t.owner.is_some() { 0.0 } else { aging(now, t.last_used, self.archive_after) })),
            ];
            // Compare borrowed strings and flags before allocating keys or values for them.
            let mut fields: serde_json::Map<_, _> = strings.into_iter()
                .filter(|(key, value)| previous.is_none_or(|row| row[*key].as_str() != *value))
                .map(|(key, value)| (key.to_owned(), json!(value)))
                .chain(flags.into_iter()
                    .filter(|(key, value)| previous.is_none_or(|row| row[*key].as_bool() != Some(*value)))
                    .map(|(key, value)| (key.to_owned(), Value::Bool(value))))
                .chain(extra.into_iter()
                    .filter(|(key, value)| previous.is_none_or(|row| row[*key] != *value))
                    .map(|(key, value)| (key.to_owned(), value)))
                .collect();
            if fields.is_empty() {
                return None;
            }
            fields.insert("id".to_owned(), json!(t.id));
            Some(fields)
        };
        let tab_json = |t: &Tab| Value::Object(tab_update(t, None).expect("no previous sidebar row"));
        let tabs = self.space_tabs(self.space);
        let group = self.agent_group(self.space);
        let agent = json!({
            "tabs": group.iter().filter_map(|&id| self.tab(id)).map(tab_json).collect::<Vec<_>>(),
            // Agent tabs a task is working in now.
            "working": group.iter().filter(|&&id| self.agent.holder(id).is_some()).count(),
            "canMute": platform::CAN_MUTE,
        });
        let spaces: Vec<Value> = self
            .spaces
            .iter()
            .map(|s| json!({ "id": s.id, "name": s.name, "color": self.accent(s), "profile": self.profiles.existing(s.profile) }))
            .collect();
        let adjacent = self.spaces.iter().position(|s| s.id == self.space).map(|index| {
            [index.checked_sub(1), index.checked_add(1)].into_iter().flatten()
                .filter_map(|index| self.spaces.get(index)).map(|space| {
                    let tabs = self.space_tabs(space.id);
                    let active = Self::space_switch_target(space, &tabs);
                    let agent_tabs = self.tabs.iter().filter(|tab| tab.space == space.id && tab.owner.is_some());
                    json!({
                        "id": space.id,
                        "active": active,
                        "chromeColor": crate::theme::css_color(self.palette.appearance_chrome(self.accent(space), self.appearance(space))),
                        "surfaceColor": self.palette.space_surface(self.accent(space)).map(crate::theme::css_color),
                        "tabGroups": space.tab_groups,
                        "collapsedTabGroups": space.collapsed_tab_groups,
                        "tabs": tabs.into_iter().map(tab_json).collect::<Vec<_>>(),
                        "agentTabs": agent_tabs.map(tab_json).collect::<Vec<_>>(),
                    })
                }).collect::<Vec<_>>()
        }).unwrap_or_default();
        let mut state = json!({
            "type": "state",
            "active": self.active,
            "tabGroups": self.current_space().map(|s| &s.tab_groups),
            "collapsedTabGroups": self.current_space().map(|s| &s.collapsed_tab_groups),
            "agent": agent,
            "space": self.space,
            "spaces": spaces,
            "adjacentSpaces": adjacent,
            "colors": SPACE_COLORS,
            "chromeColor": crate::theme::css_color(self.chrome_color()),
            "surfaceColor": self.space_surface().map(crate::theme::css_color),
            "splitShown": self.split_shown().is_some(),
            // Profiles (16): the saved and temporary ones, and what this computer can do.
            "profiles": self.profiles_menu_json(),
            "profileSupport": { "on": self.profile_support().profiles, "sharedTemporary": self.profile_support().shared_temporary },
            "sidebar": self.sidebar_mode(),
            "maximized": self.maximized,
            "commandBar": self.command_shown,
            "fullscreen": self.fullscreen,
            "archiveCount": self.library.archive.len(),
            "update": self.updater.snapshot(),
            // Tabs just archived for being left alone, said once on the Archive button.
            "archivedFlash": self.archived_flash.map_or(0, |(n, _)| n),
        });

        if self.command_open && matches!(self.command_mode, CommandMode::Updates { .. })
            && state["update"] != self.sidebar_sent["update"]
            && let Some(command) = &self.command
        {
            command.post_json(&json!({ "type": "update", "update": state["update"] }).to_string());
        }
        if let Some(previous) = self.sidebar_sent["tabs"].as_array()
            && state.as_object().is_some_and(|m| m.iter().all(|(key, value)| self.sidebar_sent[key] == *value))
            && sidebar_order_matches(&tabs, previous)
        {
            let changes: Vec<_> = tabs.iter().zip(previous).enumerate()
                .filter_map(|(i, (t, prev))| tab_update(t, Some(prev)).map(|row| (i, row)))
                .collect();
            // Task markers and site permissions still travel in the full sidebar state.
            if changes.iter().all(|(_, row)| !row.contains_key("agent") && !row.contains_key("agentSite")) {
                if !changes.is_empty() {
                    let updates: Vec<_> = changes.iter().map(|(_, row)| row).collect();
                    view.post_json(&json!({ "type": "tabMetadata", "space": self.space, "tabs": updates }).to_string());
                    for (i, row) in changes {
                        let previous = self.sidebar_sent["tabs"][i].as_object_mut().expect("sent sidebar row");
                        previous.extend(row);
                    }
                }
                return;
            }
        }
        state["tabs"] = Value::Array(tabs.into_iter().map(tab_json).collect());
        view.post_json(&state.to_string());
        self.sidebar_sent = state;
    }

    fn on_sidebar_toggle_message(&mut self, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else { return };
        match msg["cmd"].as_str() {
            Some("ready") => {
                self.sidebar_toggle_ready = true;
                self.editor.sent.remove("toggle");
                self.theme_sent = None;
                self.ui_dirty = true;
                self.sidebar_toggle_sent = None;
                self.layout();
            }
            Some("toggleSidebar") => self.run(Command::ToggleSidebar),
            Some("reloadUi") => self.reload_ui(),
            _ => {}
        }
    }

    fn update_sidebar_toggle(&mut self) {
        let state = (self.sidebar_mode(), self.chrome_color());
        if self.sidebar_toggle_ready && self.sidebar_toggle_sent != Some(state)
            && let Some(view) = &self.sidebar_toggle
        {
            view.post_json(&json!({ "sidebar": state.0, "chromeColor": crate::theme::css_color(state.1) }).to_string());
            self.sidebar_toggle_sent = Some(state);
        }
    }

    fn sidebar_mode(&self) -> &'static str {
        if self.sidebar_docked {
            "docked"
        } else if self.peek {
            "peek"
        } else {
            "hidden"
        }
    }

    // ---------------------------------------------------------------- tabs

    fn add_tab(&mut self, url: String, title: String, favicon: String, asleep: bool) -> TabId {
        let id = next_tab_id();
        self.tabs.push(Tab::new(id, url, title, favicon, asleep, self.space));
        self.ui_dirty = true;
        id
    }

    /// Open a today tab in the current space: right after `opener` (the tab whose link opened
    /// it) when that's a today tab too, otherwise at the top of today.
    fn open_tab(&mut self, url: String, activate: bool, opener: Option<TabId>) -> TabId {
        let profile = if self.env_ready {
            self.profile_for(Opened::User, None)
        } else {
            // WebView2 can only report profile support once its environment is ready.
            // Keep the saved default until ensure_webview can validate it.
            self.profiles.existing(self.current_space().and_then(|space| space.profile))
        };
        self.open_tab_in(url, activate, opener, profile)
    }

    fn open_launch_urls(&mut self, urls: Vec<String>) {
        let mut previous = self.active;
        for (i, url) in urls.into_iter().enumerate() {
            previous = Some(self.open_tab(normalize_cli_url(&url), i == 0, previous));
        }
    }

    fn open_forwarded_urls(&mut self, urls: Vec<String>) {
        if !urls.is_empty() {
            self.close_command_bar(false);
            self.open_launch_urls(urls);
        }
        self.host.foreground_launch();
        self.focus_content();
    }

    /// `open_tab` in profile `profile` (16).
    fn open_tab_in(&mut self, url: String, activate: bool, opener: Option<TabId>, profile: Option<ProfileId>) -> TabId {
        let id = next_tab_id();
        self.insert_today_tab(id, url, self.space, opener, profile);
        if activate {
            self.ensure_webview(id);
            self.activate(id);
        } else if self.env_ready {
            self.start_background(id);
        }
        id
    }

    fn insert_today_tab(&mut self, id: TabId, url: String, space: SpaceId, opener: Option<TabId>, profile: Option<ProfileId>) {
        let after = opener.and_then(|o| self.tabs.iter().position(|t| t.id == o && t.space == space && t.pin.is_none()));
        let pos = match after {
            Some(i) => i + 1,
            None => self.tabs.iter().position(|t| t.space == space && t.pin.is_none()).unwrap_or(self.tabs.len()),
        };
        let background = self.navigation_background(space, &url);
        let mut tab = Tab::new(id, url, String::new(), String::new(), false, space);
        tab.loading = true;
        tab.background = background;
        tab.profile = profile;
        self.tabs.insert(pos.min(self.tabs.len()), tab);
        self.ui_dirty = true;
    }

    fn popup_context(&mut self, opener: TabViewId) -> Option<(SpaceId, Option<ProfileId>)> {
        let tab = self.tab(opener.tab).filter(|t| t.accepts_view(opener) && t.view.is_some())?;
        let (space, profile) = (tab.space, tab.profile);
        Some((space, self.profile_for(Opened::Popup(profile), Some(space))))
    }

    #[cfg(windows)]
    fn open_native_popup(&mut self, opener: TabViewId, url: String, request: platform::PopupRequest) {
        let Some((space, profile)) = self.popup_context(opener) else { return };
        let id = next_tab_id();
        self.insert_today_tab(id, url, space, Some(opener.tab), profile);
        self.tab_mut(id).expect("just inserted").popup = Some((opener, request));
        self.ensure_webview(id);
        if space == self.space {
            self.activate(id);
        }
    }

    #[cfg(target_os = "macos")]
    fn adopt_native_popup(&mut self, opener: TabViewId, key: TabViewId, url: String, result: Result<View, String>) {
        let Some((space, profile)) = self.popup_context(opener) else { return };
        self.insert_today_tab(key.tab, url, space, Some(opener.tab), profile);
        let pane = self.pane_index(key.tab);
        let tab = self.tab_mut(key.tab).expect("just inserted");
        tab.begin_view(key, pane);
        tab.pending_url = None; // WebKit owns the first navigation of its popup.
        tab.loading = tab.url != "about:blank";
        tab.popup = tab.loading.then_some(opener);
        let result = result.and_then(|view| {
            self.host.move_to_pane(&view, pane)?;
            Ok(view)
        });
        self.tab_view_ready(key, result);
        if space == self.space {
            self.activate(key.tab);
        }
    }

    #[cfg(target_os = "macos")]
    fn dismiss_download_popup(&mut self, download: &Download) {
        let id = download.tab;
        let Some(tab) = self.tab(id).filter(|t| t.pin.is_none()) else { return };
        let Some(opener) = tab.popup else { return };
        if !self.tab(opener.tab).is_some_and(|t| t.accepts_view(opener) && t.space == tab.space) {
            return;
        }
        if self.active == Some(id) {
            self.activate(opener.tab);
            self.focus_content();
        }
        // There was no page to archive or reopen.
        self.tab_mut(id).expect("checked above").url.clear();
        self.remove_tab(id, false);
    }

    fn tab_view_ready(&mut self, key: TabViewId, result: Result<View, String>) {
        let Some(tab) = self.tab(key.tab).filter(|t| t.creating && t.view_id == Some(key)) else { return };
        if !tab.accepts_view(key) {
            // A profile move superseded this request while the controller was starting.
            drop(result);
            self.tab_mut(key.tab).expect("checked above").reset_view();
            self.ensure_webview(key.tab);
            return;
        }
        if let Err(e) = result.and_then(|view| self.setup_tab(key, view)) {
            self.tab_view_failed(key.tab, &e);
        }
    }

    /// Bring back the last session. Its tabs stay asleep (no webview) until they're first shown.
    fn restore(&mut self, s: session::Session) {
        self.editor.presets = s.presets;
        self.profiles = Profiles::from_saved(&s.profiles, s.next_profile);
        // Older sessions shared Main, or a single imported Arc profile. Preserve the
        // first space's cookies and give the remaining spaces clean persistent stores.
        let mut spaces = Vec::new();
        let mut owners = HashMap::new();
        for saved in &s.spaces {
            let mut space = self.new_space(saved.name.clone(), saved.color.clone());
            space.appearance = saved.appearance.clone();
            space.profile = if owners.contains_key(&saved.profile) {
                Some(self.profiles.add_for_space(&space.name, &space.color))
            } else {
                saved.profile
            };
            owners.insert(space.profile, space.id);
            spaces.push(space.id);
            self.spaces.push(space);
        }
        let now = now_secs();
        let ids: Vec<TabId> = s
            .tabs
            .iter()
            .map(|t| {
                let id = self.add_tab(t.page.url.clone(), t.page.title.clone(), t.page.favicon.clone(), true);
                let tab = self.tabs.last_mut().expect("just added");
                tab.space = spaces[t.space];
                tab.group = t.group.clone();
                tab.color = t.color.clone();
                tab.pin = t.pin.as_ref().map(|p| Page::new(&p.url, &p.title, &p.favicon));
                tab.last_used = if t.last_used == 0 { now } else { t.last_used };
                // Repair tabs moved by older versions, including internal pages opened
                // in Main. Retain explicit profiles used only in this space.
                tab.profile = if t.profile.is_none() || *owners.entry(t.profile).or_insert(tab.space) != tab.space {
                    self.spaces[t.space].profile
                } else {
                    t.profile
                };
                // Coming back to it isn't a new visit.
                tab.recorded_url = tab.url.clone();
                id
            })
            .collect();
        for (&space, saved) in spaces.iter().zip(&s.spaces) {
            if let Some(sp) = self.space_mut(space) {
                sp.active = saved.active.map(|i| ids[i]);
                sp.arc_source = saved.arc_source.clone();
                sp.tab_groups = saved.tab_groups.clone();
                sp.collapsed_tab_groups = saved.collapsed_tab_groups.clone();
            }
        }
        self.split = s.split.map(|(l, r)| Split { left: ids[l], right: ids[r], ratio: s.split_ratio.unwrap_or(SPLIT_EVEN_RATIO) });
        self.space = spaces[s.space];
        let order = self.space_order(self.space);
        let remembered = self.current_space().and_then(|sp| sp.active).filter(|id| order.contains(id));
        if let Some(id) = remembered.or_else(|| order.first().copied()) {
            self.activate(id);
        }
    }

    /// Start creating a tab's webview, unless it has one or is getting one.
    fn ensure_webview(&mut self, id: TabId) {
        if !self.env_ready {
            return;
        }
        let pane = self.pane_index(id);
        let Some(tab) = self.tab(id) else { return };
        if tab.view.is_some() || tab.creating || tab.crashed || tab.retry_url.is_some() {
            return;
        }
        // Restored and moved tabs may still hold their old pane color before navigation starts.
        let background = if tab.load_url().starts_with(UI_ORIGIN) {
            self.navigation_background(tab.space, tab.load_url())
        } else {
            tab.background
        };
        let tab = self.tab_mut(id).expect("checked above");
        tab.background = background;
        let key = TabViewId::new(id);
        tab.begin_view(key, pane);
        let profile = tab.profile;
        let store = self.profiles.store(profile);
        // Never silently open an isolated tab in the default cookie jar.
        if profile.is_some() && (!self.profile_support().profiles || store == Store::Main) {
            let text = "This space needs macOS 14 or a current WebView2 runtime for separate sign-ins.";
            if let Some(view) = &self.ui {
                view.post_json(&json!({ "type": "profileError", "text": text }).to_string());
            }
            self.tab_view_failed(id, text);
            return;
        }
        if let Err(e) = self.host.create_tab_view(key, pane, &self.ui_dir, background, &store) {
            self.tab_view_failed(id, &e);
        }
    }

    fn setup_tab(&mut self, key: TabViewId, view: View) -> Result<(), String> {
        let id = key.tab;
        let tab = self.tab(id).expect("checked by tab_view_ready");
        view.set_background(tab.background);
        // A split may have started or ended while the webview was starting.
        let pane = self.pane_index(id);
        if pane != tab.pane {
            self.host.move_to_pane(&view, pane)?;
        }
        view.configure_tab(key, &self.ui_dir)?;
        view.set_performance(self.view_policy(id), &self.performance.prefs.exceptions);
        // Agent tabs start muted (WebKit can't mute: a no-op on macOS).
        if tab.owner.is_some() {
            view.toggle_mute();
        }

        let visible = self.visible_tabs().contains(&id);
        let bounds = self.tab_bounds(id);
        view.set_bounds(bounds);
        view.set_visible(visible && !self.minimized);
        if !visible {
            view.set_memory_target(false);
        }

        #[cfg(windows)]
        let popup = self.tab_mut(id).expect("checked above").popup.take();
        #[cfg(windows)]
        if let Some((opener, request)) = popup {
            if self.popup_context(opener).is_none() {
                return Err("the popup's opener was closed or replaced".into());
            }
            // WebView2 starts the requested navigation when this deferral completes.
            request.attach(&view)?;
        } else {
            view.navigate(self.tab(id).expect("checked above").load_url())?;
        }
        #[cfg(target_os = "macos")]
        if let Some(url) = self.tab(id).expect("checked above").pending_url.as_deref() {
            view.navigate(url)?;
        }

        let tab = self.tab_mut(id).expect("checked above");
        tab.pending_url = None;
        tab.creating = false;
        tab.pane = pane;
        tab.bounds = bounds;
        tab.view = Some(view);
        if tab.url == "about:blank" {
            tab.loading = false;
        }
        let focus = tab.url != NEW_TAB_URL;
        if self.active == Some(id) && focus {
            self.focus_content();
        }
        self.ui_dirty = true;
        Ok(())
    }

    fn tab_view_failed(&mut self, id: TabId, error: &str) {
        log(&format!("tab {id}: webview failed: {error}"));
        if let Some(tab) = self.tab_mut(id) {
            tab.fail_view();
        }
        if self.active == Some(id) && !self.minimized {
            self.focus_content();
        }
        self.ui_dirty = true;
    }

    fn tab_renderer_exited(&mut self, id: TabId) {
        let Some(tab) = self.tab_mut(id) else { return };
        tab.crashed = true;
        tab.loading = false;
        tab.audible = false;
        tab.suspending = false;
        if let Some(view) = &tab.view {
            view.set_visible(false);
        }
        if self.active == Some(id) {
            self.set_fullscreen(false);
            if !self.minimized {
                self.focus_content();
            }
        }
        self.ui_dirty = true;
    }

    /// Show a tab, switching to its space.
    fn activate(&mut self, id: TabId) {
        if self.active == Some(id) || self.tab(id).is_none() {
            return;
        }
        self.set_fullscreen(false);
        let before = self.visible_tabs();
        self.set_active(Some(id), &before);
    }

    /// Change the active tab, given the tabs that were on screen before.
    fn set_active(&mut self, id: Option<TabId>, before: &[TabId]) {
        if self.active != id && (self.command_open || self.command_pending.is_some()) {
            self.close_command_bar(false);
        }
        if let Some(space) = id.and_then(|id| self.tab(id)).map(|t| t.space) {
            self.space = space;
        }
        self.active = id;
        self.remember_active();
        self.sync_views(before);
        self.update_window_title();
    }

    /// Coming back to a space shows the tab that was active in it.
    fn remember_active(&mut self) {
        let (space, active) = (self.space, self.active);
        if let (Some(sp), Some(_)) = (self.space_mut(space), active) {
            sp.active = active;
        }
    }

    /// Keep the current split or active tab rendering while a preview displays its source.
    fn visible_tabs(&self) -> Vec<TabId> {
        let mut tabs = match self.split_shown() {
            Some(s) if !self.fullscreen => vec![s.left, s.right],
            _ => self.active.into_iter().collect(),
        };
        if let Some((source, _)) = self.split_preview() && !tabs.contains(&source) {
            tabs.push(source);
        }
        tabs
    }

    fn split_shown(&self) -> Option<Split> {
        self.split.filter(|s| self.active.is_some_and(|a| s.has(a)))
    }

    /// The card pane a tab's webview belongs in.
    fn pane_index(&self, id: TabId) -> usize {
        usize::from(self.split.is_some_and(|s| s.right == id))
    }

    /// Move a tab's webview into the card pane it belongs in now.
    fn place_in_pane(&mut self, id: TabId) {
        let want = self.pane_index(id);
        let Some(tab) = self.tab_mut(id) else { return };
        // While creation is in flight, pane records the parent requested from
        // the OS. setup_tab needs that original value to reparent on completion.
        if tab.pane == want || tab.creating {
            return;
        }
        if let Some(view) = tab.view.clone() {
            if let Err(error) = self.host.move_to_pane(&view, want) {
                log(&format!("could not move tab {id} to pane {want}: {error}"));
                view.close();
                let tab = self.tab_mut(id).expect("checked above");
                tab.view = None;
                tab.fail_view();
                return;
            }
            let tab = self.tab_mut(id).expect("checked above");
            tab.bounds = Rect::default();
            tab.pane = want;
        } else {
            tab.pane = want;
        }
    }

    /// Lay out, show the tabs that should be on screen and hide the rest of `before` (and close
    /// the views in `closing`).
    ///
    /// A webview that is shown again has no picture until its page draws, so hiding the old tab
    /// and showing the new one at once flashes a plain color in between. Where an incoming tab
    /// takes exactly the place of an outgoing one (same pane, same size: a tab switch, a space
    /// switch, closing a tab), the incoming one goes underneath and the outgoing one stays on
    /// screen until the incoming page says it has drawn (`finish_swap`), or `SWAP_TIMEOUT_MS`.
    fn sync_views(&mut self, before: &[TabId]) {
        if self.split_preview().is_some() {
            self.close_command_bar(false);
        }
        let after = self.visible_tabs();
        for &id in &after {
            self.ensure_webview(id);
        }
        // Ends a pending swap first if the cards moved or changed size.
        self.layout();
        let now = Instant::now();
        let secs = now_secs();
        let minimized = self.minimized;

        // Outgoing tabs from a swap still in progress (minus any that are back on screen).
        let mut prior = std::mem::take(&mut self.retiring);
        // Tabs coming on screen that aren't on it now (an outgoing tab still showing is).
        let on_screen = |id: TabId| before.contains(&id) || prior.iter().any(|r| !r.close && r.id == id);
        let incoming: Vec<(usize, Rect, View)> = self
            .tabs
            .iter()
            .filter(|t| after.contains(&t.id) && !on_screen(t.id))
            .filter_map(|t| Some((t.pane, t.bounds, t.view.clone()?)))
            .collect();
        prior.retain(|r| r.close || !after.contains(&r.id));
        // Tabs leaving the screen now, and the views of closed tabs.
        let mut leaving = Vec::new();
        for &id in before {
            if after.contains(&id) || prior.iter().any(|r| !r.close && r.id == id) {
                continue;
            }
            if let Some(t) = self.tab(id)
                && let Some(view) = t.view.clone()
            {
                leaving.push(Retiring { id, view, pane: t.pane, bounds: t.bounds, close: false });
            }
        }
        leaving.append(&mut self.closing);
        // Nothing new on screen (say, a background tab closed): a swap in progress carries on,
        // still waiting for the tab it was waiting for.
        let carry_on = incoming.is_empty() && self.swap_pending.is_some() && !prior.is_empty();
        if carry_on {
            self.retiring = prior;
        } else {
            leaving.append(&mut prior);
        }

        let replaces = |r: &Retiring, (pane, bounds, _): &(usize, Rect, View)| r.pane == *pane && r.bounds == *bounds;
        let hold = platform::HOLD_OUTGOING_TABS && !minimized;
        let (held, done): (Vec<Retiring>, Vec<Retiring>) =
            leaving.into_iter().partition(|r| hold && incoming.iter().any(|i| replaces(r, i)));
        let waiting: Vec<View> =
            incoming.iter().filter(|i| held.iter().any(|r| replaces(r, i))).map(|i| i.2.clone()).collect();
        // Underneath before it shows, so the outgoing tab stays in front.
        for v in &waiting {
            v.send_to_back();
        }

        for tab in self.tabs.iter_mut().filter(|t| after.contains(&t.id)) {
            tab.last_active = now;
            tab.last_used = secs;
            tab.suspended = false;
            if let Some(v) = &tab.view {
                v.set_visible(!minimized && !tab.crashed); // also resumes a suspended page
                v.set_memory_target(true);
            }
        }
        for tab in self.tabs.iter_mut().filter(|t| before.contains(&t.id) && !after.contains(&t.id)) {
            tab.last_active = now;
            tab.last_used = secs;
        }
        for r in done {
            self.retire(r, &after);
        }

        if carry_on {
            // `retiring`, its nonce and its timer stay as they are.
        } else if held.is_empty() {
            if self.swap_pending.take().is_some() {
                self.host.kill_timer(TIMER_SWAP);
            }
        } else {
            self.frame_nonce += 1;
            let nonce = self.frame_nonce;
            self.swap_pending = Some(nonce);
            self.retiring = held;
            self.retiring_rects = self.pane_rects();
            let script = frame_signal_script(nonce);
            for v in &waiting {
                v.eval(&script);
            }
            self.host.set_timer(TIMER_SWAP, SWAP_TIMEOUT_MS);
        }
        self.ui_dirty = true;
    }

    /// Take an outgoing tab off the screen: close its view if the tab is gone, otherwise hide it
    /// (unless it's back on screen, in `visible`).
    fn retire(&self, r: Retiring, visible: &[TabId]) {
        if r.close {
            r.view.close();
        } else if !visible.contains(&r.id) {
            // The tab's view now, in case it was replaced meanwhile.
            if let Some(v) = self.tab(r.id).and_then(|t| t.view.as_ref()) {
                if self.agent.holder(r.id).is_some() {
                    // A task works in it: off the card but still rendering (`park_agent_tabs`).
                    v.set_bounds(self.park_bounds(r.id));
                } else {
                    v.set_visible(false);
                    v.set_memory_target(false);
                }
            }
        }
    }

    /// The incoming tabs have drawn (or took too long): take the outgoing ones away.
    fn finish_swap(&mut self) {
        if self.swap_pending.take().is_some() {
            self.host.kill_timer(TIMER_SWAP);
        }
        let visible = self.visible_tabs();
        for r in std::mem::take(&mut self.retiring) {
            self.retire(r, &visible);
        }
    }

    /// A tab's view is going away. If it's on screen (in `before`), it waits in `closing` so
    /// the next `sync_views` can keep it there until the tab replacing it has drawn.
    fn close_view(&mut self, id: TabId, view: View, pane: usize, bounds: Rect, before: &[TabId]) {
        if before.contains(&id) {
            view.exit_fullscreen();
            self.closing.push(Retiring { id, view, pane, bounds, close: true });
        } else if let Some(r) = self.retiring.iter_mut().find(|r| r.id == id && !r.close) {
            // Still showing from a swap in progress: close it when that ends.
            r.view = view;
            r.close = true;
        } else {
            view.close();
        }
    }

    /// Ctrl+W or a tab's close button. A pinned tab only unloads, back to its own page.
    fn close_tab(&mut self, id: TabId) {
        match self.tab(id) {
            Some(t) if t.pin.is_some() => self.unload_tab(id),
            Some(_) => self.remove_tab(id, true),
            None => {}
        }
    }

    /// Close a tab for good; its page goes to the archive. `by_hand`: Ctrl+Shift+T reopens it.
    fn remove_tab(&mut self, id: TabId, by_hand: bool) {
        self.remove_tabs(&[id], by_hand);
    }

    /// Close an entire selection in one pass. Rebuilding the sidebar order and
    /// positioning the native views for every archived tab can stall the UI.
    fn remove_tabs(&mut self, ids: &[TabId], by_hand: bool) {
        if ids.is_empty() { return; }
        let selected: HashSet<_> = ids.iter().copied().collect();
        let active = self.active.filter(|id| selected.contains(id));
        if active.is_some() && self.fullscreen {
            self.set_fullscreen(false);
        }
        let before = self.visible_tabs();
        let order = active.map(|_| self.space_order(self.space)).unwrap_or_default();
        let mut removed: Vec<_> = self.tabs.extract_if(.., |t| selected.contains(&t.id)).collect();
        if removed.is_empty() { return; }
        // Put the previously visible pages at the front of the archive.
        removed.sort_by_key(|t| before.contains(&t.id));
        let now = now_secs();
        for tab in removed {
            let id = tab.id;
            self.agent_tab_gone(id);
            self.end_split_with(id);
            if by_hand && !tab.url.is_empty() && tab.url != NEW_TAB_URL {
                self.closed.push((tab.space, tab.url.clone()));
                if self.closed.len() > MAX_CLOSED_TABS {
                    self.closed.remove(0);
                }
            }
            self.library.archive(tab.page(), now);
            if let Some(v) = tab.view {
                self.close_view(id, v, tab.pane, tab.bounds, &before);
            }
        }
        for sp in &mut self.spaces {
            if sp.active.is_some_and(|id| selected.contains(&id)) {
                sp.active = None;
            }
        }
        if let Some(id) = active {
            // Clear is an archive operation. Only manually closing the last tab quits.
            if self.tabs.is_empty() && by_hand {
                self.active = None;
                self.host.close_window();
            } else {
                self.replace_active(id, &order, &before, true);
            }
        } else if before.iter().any(|id| selected.contains(id)) {
            self.sync_views(&before);
        }
        self.ui_dirty = true;
    }

    /// A pinned tab lets go of its webview and goes back to its own page.
    fn unload_tab(&mut self, id: TabId) {
        let Some(space) = self.tab(id).map(|t| t.space) else { return };
        if self.active == Some(id) && self.fullscreen {
            self.set_fullscreen(false);
        }
        let order = self.space_order(space);
        let before = self.visible_tabs();
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(pin) = tab.pin.clone() else { return };
        let old = tab.view.take().map(|v| (v, tab.pane, tab.bounds));
        self.agent_tab_gone(id);
        let Some(tab) = self.tab_mut(id) else { return };
        tab.reset_view();
        tab.pending_url = Some(pin.url.clone());
        tab.url = pin.url;
        tab.title = pin.title;
        tab.favicon = pin.favicon;
        tab.loading = false;
        tab.crashed = false;
        tab.background = WHITE;
        if let Some((v, pane, bounds)) = old {
            self.close_view(id, v, pane, bounds, &before);
        }
        self.end_split_with(id);
        if self.active == Some(id) {
            self.replace_active(id, &order, &before, false);
        } else {
            self.sync_views(&before);
        }
        self.ui_dirty = true;
    }

    /// The active tab went away (closed, unloaded, moved to another space): show the next
    /// one in the list. If only unloaded pinned tabs are left, `load_pinned` loads the first
    /// of them; otherwise a new tab page opens.
    fn replace_active(&mut self, gone: TabId, order: &[TabId], before: &[TabId], load_pinned: bool) {
        let next = replacement_tab(&self.tabs, self.space, gone, order, before, load_pinned);
        match next {
            Some(next) => {
                self.set_active(Some(next), before);
                self.focus_content();
            }
            None => {
                self.active = None;
                self.sync_views(before);
                self.open_tab(NEW_TAB_URL.to_string(), true, None);
            }
        }
    }

    /// Move a tab to position `to` among its space's pinned or today tabs. `pinned` pins or
    /// unpins it on the way; pinning makes the page it's on its own.
    fn move_tab(&mut self, id: TabId, to: usize, pinned: Option<bool>) {
        self.move_tab_in_group(id, to, pinned, None);
    }

    /// Sidebar drops can set a group and use a position within it.
    fn move_tab_in_group(&mut self, id: TabId, to: usize, pinned: Option<bool>, group: Option<Option<String>>) {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        if let Some(Some(name)) = &group
            && !self.spaces.iter().any(|s| s.id == self.tabs[from].space && s.tab_groups.contains(name))
        {
            return;
        }
        let mut tab = self.tabs.remove(from);
        let within_group = group.is_some();
        if let Some(group) = group {
            tab.group = group;
        }
        // An agent tab put among the user's own is theirs now ("Keep this tab").
        let was_agent = tab.owner.take().is_some();
        tab.agent_until = None;
        let pin = pinned.unwrap_or(tab.pin.is_some()) && tab.url != NEW_TAB_URL;
        if pin && tab.pin.is_none() {
            let url = if tab.view.is_some() { tab.url.clone() } else { tab.pending_url.clone().unwrap_or(tab.url.clone()) };
            tab.pin = Some(Page::new(&url, &tab.title, &tab.favicon));
        } else if !pin && tab.pin.is_some() {
            tab.pin = None;
            tab.suspended = tab.view.is_none();
        }
        let space = tab.space;
        let section: Vec<usize> = self.tabs.iter().enumerate()
            .filter(|(_, t)| t.space == space && t.owner.is_none() && t.pin.is_some() == pin && (!within_group || t.group == tab.group))
            .map(|(i, _)| i).collect();
        let pos = match section.get(to) {
            Some(&i) => i,
            None => section.last().map_or(self.tabs.len(), |&i| i + 1),
        };
        self.tabs.insert(pos, tab);
        if was_agent { self.apply_tab_performance(id); }
        self.ui_dirty = true;
    }

    /// Archive the current space's today tabs (the sidebar's "Clear").
    fn clear_today(&mut self) {
        let space = self.space;
        let ids: Vec<_> = self.tabs.iter()
            .filter(|t| t.space == space && t.pin.is_none() && t.owner.is_none())
            .map(|t| t.id).collect();
        self.remove_tabs(&ids, false);
    }

    /// Today tabs nobody has looked at for a while go to the archive, like Arc. Pinned tabs,
    /// tabs on screen or playing sound, and the tab each space shows are kept.
    fn archive_idle_tabs(&mut self) {
        let now = now_secs();
        let visible = self.visible_tabs();
        let mut shown: Vec<TabId> = self.spaces.iter().filter_map(|s| s.active).collect();
        shown.extend(visible);
        // Nor are the tabs a task is working in.
        shown.extend(self.agent.held_tabs());
        let idle = idle_tabs(&self.tabs, now, self.archive_after, &shown);
        if !idle.is_empty() {
            self.archived_flash = Some((idle.len(), Instant::now()));
        }
        self.remove_tabs(&idle, false);
    }

    // ---------------------------------------------------------------- spaces

    fn add_space(&mut self, name: String, color: String) -> SpaceId {
        let mut space = self.new_space(name, color);
        let id = space.id;
        if self.spaces.is_empty() {
            self.space = id;
        } else {
            space.profile = Some(self.profiles.add_for_space(&space.name, &space.color));
        }
        self.spaces.push(space);
        self.ui_dirty = true;
        id
    }

    fn new_space(&mut self, name: String, color: String) -> Space {
        let id = self.next_space_id;
        self.next_space_id += 1;
        let n = self.spaces.len();
        let name = match name.trim() {
            "" if n == 0 => "Home".to_string(),
            "" => format!("Space {}", n + 1),
            name => name.chars().take(MAX_SPACE_NAME).collect(),
        };
        let color = pastel_color(&color).unwrap_or(SPACE_COLORS[n % SPACE_COLORS.len()]).to_string();
        Space {
            appearance: Value::Null, id, name, color, tab_groups: Vec::new(), collapsed_tab_groups: Vec::new(), active: None, profile: None, arc_source: None,
        }
    }

    /// A space's user tabs in sidebar order: pinned first, then today, grouped in each section.
    fn space_order(&self, space: SpaceId) -> Vec<TabId> {
        self.space_tabs(space).into_iter().map(|t| t.id).collect()
    }

    fn space_tabs(&self, space: SpaceId) -> Vec<&Tab> {
        let groups = self.spaces.iter().find(|s| s.id == space).map_or(&[][..], |s| s.tab_groups.as_slice());
        let mut tabs: Vec<&Tab> = self.tabs.iter().filter(|t| t.space == space && t.owner.is_none()).collect();
        if groups.is_empty() {
            tabs.sort_by_key(|t| t.pin.is_none());
            return tabs;
        }
        let mut group_positions = HashMap::with_capacity(groups.len());
        for (i, name) in groups.iter().enumerate() {
            group_positions.entry(name.as_str()).or_insert(i + 1);
        }
        tabs.sort_by_cached_key(|t| {
            let group = t.group.as_deref().and_then(|g| group_positions.get(g));
            (t.pin.is_none(), group.copied().unwrap_or(0))
        });
        tabs
    }

    /// A space's agent tabs (its Agent group), oldest first.
    fn agent_group(&self, space: SpaceId) -> Vec<TabId> {
        self.tabs.iter().filter(|t| t.space == space && t.owner.is_some()).map(|t| t.id).collect()
    }

    fn space_mut(&mut self, id: SpaceId) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|s| s.id == id)
    }

    fn set_space_color(&mut self, id: SpaceId, color: &str) -> Option<String> {
        let color = pastel_color(color)?;
        if self.editor.space == Some(id) { self.close_command_bar(false); }
        let space = self.space_mut(id)?;
        let custom = !space.appearance.is_null();
        if custom {
            space.appearance["points"] = json!([{"color":color,"x":0.5,"y":0.5}]);
            space.appearance["intensity"] = json!(40);
        }
        let previous = std::mem::replace(&mut space.color, color.to_string());
        if custom || previous != color {
            self.ui_dirty = true;
            if self.space == id {
                self.layout();
            }
        }
        Some(previous)
    }

    fn current_space(&self) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == self.space)
    }

    fn space_switch_target(space: &Space, tabs: &[&Tab]) -> Option<TabId> {
        space.active.filter(|&id| tabs.iter().any(|tab| tab.id == id))
            .or_else(|| tabs.iter().find(|tab| !tab.unloaded()).map(|tab| tab.id))
            .or_else(|| tabs.first().map(|tab| tab.id))
    }

    /// Show another space, with the tab it showed last (an empty space gets a new tab page).
    fn switch_space(&mut self, space: SpaceId) {
        let Some(destination) = self.spaces.iter().find(|s| s.id == space && s.id != self.space) else { return };
        let target = Self::space_switch_target(destination, &self.space_tabs(space));
        self.close_command_bar(false);
        match target {
            Some(id) => {
                self.activate(id);
                self.focus_content();
            }
            None => {
                self.space = space;
                self.open_tab(NEW_TAB_URL.to_string(), true, None);
            }
        }
        self.ui_dirty = true;
    }

    /// Delete a space. Its tabs (pinned ones too) go to the archive, so nothing is lost.
    fn delete_space(&mut self, space: SpaceId) {
        let Some(index) = self.spaces.iter().position(|s| s.id == space) else { return };
        if self.spaces.len() < 2 {
            return;
        }
        if space == self.space {
            let neighbor = self.spaces[if index == 0 { 1 } else { index - 1 }].id;
            self.switch_space(neighbor);
        }
        if self.split.is_some_and(|s| self.tab(s.left).is_some_and(|t| t.space == space)) {
            self.split = None;
        }
        let now = now_secs();
        let (gone, kept): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| t.space == space);
        self.tabs = kept;
        for tab in gone {
            self.agent_tab_gone(tab.id);
            self.library.archive(tab.page(), now);
            if let Some(v) = tab.view.clone() {
                // Its tabs are off screen by now, but one may still be leaving it.
                self.close_view(tab.id, v, tab.pane, tab.bounds, &[]);
            }
        }
        self.spaces.retain(|s| s.id != space);
        self.closed.retain(|(id, _)| *id != space);
        self.library_changed("passwords");
        self.queue_session();
        self.queue_library();
        self.ui_dirty = true;
    }

    /// Move a tab to another space: to the top of its today tabs, or after its pinned tabs.
    fn move_to_space(&mut self, id: TabId, space: SpaceId) {
        let Some(from_space) = self.tab(id).map(|t| t.space) else { return };
        let Some(destination) = self.spaces.iter().find(|s| s.id == space) else { return };
        let profile = destination.profile;
        if from_space == space || self.agent.is_signin_tab(id) {
            return;
        }
        if self.active == Some(id) && self.fullscreen {
            self.set_fullscreen(false);
        }
        let order = self.space_order(from_space);
        let before = self.visible_tabs();
        self.end_split_with(id);
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else { return };
        let mut tab = self.tabs.remove(from);
        // A live webview cannot change its cookie jar. Drop the old view (and any
        // outstanding popup request) before this tab can be shown in its new space.
        if tab.profile != profile {
            if let Some(view) = tab.view.take() {
                self.close_view(id, view, tab.pane, tab.bounds, &before);
            }
            tab.reset_view();
            tab.profile = profile;
            tab.pending_url = Some(tab.load_url().to_string());
            tab.loading = false;
            tab.crashed = false;
        }
        tab.space = space;
        tab.group = None;
        let pos = if tab.pin.is_some() {
            self.tabs.iter().rposition(|t| t.space == space && t.pin.is_some()).map_or(self.tabs.len(), |i| i + 1)
        } else {
            self.tabs.iter().position(|t| t.space == space && t.pin.is_none()).unwrap_or(self.tabs.len())
        };
        self.tabs.insert(pos, tab);
        for sp in &mut self.spaces {
            if sp.active == Some(id) {
                sp.active = None;
            }
        }
        if self.active == Some(id) {
            self.replace_active(id, &order, &before, true);
        } else {
            self.sync_views(&before);
        }
        self.ui_dirty = true;
    }

    // ---------------------------------------------------------------- split view

    /// The other user tabs the source can split with, in sidebar order.
    fn split_targets(&self, source: TabId, exclude_companion: bool) -> Vec<&Tab> {
        let Some(tab) = self.tab(source).filter(|t| t.space == self.space) else { return Vec::new() };
        let pair = self.split.filter(|split| exclude_companion && split.has(source));
        self.space_tabs(tab.space).into_iter().filter(|tab| {
            tab.id != source && pair.is_none_or(|split| !split.has(tab.id))
        }).collect()
    }

    /// Show `other` beside the active tab.
    fn split_with(&mut self, other: TabId) {
        let Some(active) = self.active else { return };
        self.split_tabs(active, other);
    }

    fn split_tabs(&mut self, left: TabId, right: TabId) {
        self.show_tab_pair(left, right, left);
    }

    fn show_tab_pair(&mut self, left: TabId, right: TabId, active: TabId) {
        if self.split_preview().is_some() {
            self.close_command_bar(false);
        }
        let (Some(a), Some(o)) = (self.tab(left), self.tab(right)) else { return };
        if left == right || a.space != o.space {
            return;
        }
        let same_section = a.pin.is_some() == o.pin.is_some();
        self.set_fullscreen(false);
        let before = self.visible_tabs();
        if let Some(old) = self.split.take() {
            self.place_in_pane(old.right);
        }
        self.split_drag = None;
        self.split = Some(Split { left, right, ratio: SPLIT_EVEN_RATIO });
        // Keep the pair together in the sidebar.
        if same_section && let Some(from) = self.tabs.iter().position(|t| t.id == right) {
            let tab = self.tabs.remove(from);
            let at = self.tabs.iter().position(|t| t.id == left).map_or(self.tabs.len(), |i| i + 1);
            self.tabs.insert(at, tab);
        }
        self.place_in_pane(left);
        self.place_in_pane(right);
        self.set_active(Some(active), &before);
        self.focus_content();
    }

    fn separate(&mut self) {
        let before = self.visible_tabs();
        if let Some(s) = self.split.take() {
            self.place_in_pane(s.right);
            self.sync_views(&before);
            self.focus_content();
        }
    }

    /// The split `id` is part of ends (it closed, unloaded or moved away).
    fn end_split_with(&mut self, id: TabId) {
        if let Some(s) = self.split.filter(|s| s.has(id)) {
            self.split = None;
            self.place_in_pane(s.right);
        }
    }

    /// Ctrl+\: separate the split on screen, or show the active tab beside the tab used most
    /// recently before it (a new tab page if there's none).
    fn toggle_split(&mut self) {
        if self.split_shown().is_some() {
            self.separate();
            return;
        }
        let Some(active) = self.active else { return };
        let recent = self
            .space_order(self.space)
            .into_iter()
            .filter(|&id| id != active)
            .filter_map(|id| self.tab(id))
            .filter(|t| !t.unloaded())
            .max_by_key(|t| t.last_active)
            .map(|t| t.id);
        let other = match recent {
            Some(id) => id,
            None => self.open_tab(NEW_TAB_URL.to_string(), false, Some(active)),
        };
        self.split_with(other);
    }

    fn stop_active(&mut self) {
        let Some(id) = self.active else { return };
        let Some(tab) = self.tab_mut(id) else { return };
        if let Some(view) = &tab.view {
            view.stop();
        } else if tab.loading {
            tab.stop_before_open();
            self.ui_dirty = true;
            self.wake_page_reads(id);
            self.drain_background();
        }
    }

    fn navigate_active(&mut self, url: String) {
        if let Some(id) = self.active {
            self.navigate_tab(id, url);
        }
    }

    fn navigate_tab(&mut self, id: TabId, url: String) {
        let visible = !self.minimized && self.visible_tabs().contains(&id);
        let focus = visible && self.active == Some(id) && !self.command_shown;
        let Some(tab) = self.tab_mut(id) else { return };
        #[cfg(target_os = "macos")]
        tab.popup.take();
        match &tab.view {
            Some(view) => {
                if let Err(e) = view.navigate(&url) {
                    log(&format!("navigation failed: {e}"));
                    tab.retry_url = Some(url);
                    tab.loading = false;
                    tab.document_ready = false;
                    self.ui_dirty = true;
                    self.drain_background();
                    return;
                }
                let recovered = std::mem::take(&mut tab.crashed);
                let retry = tab.retry_url.take().is_some();
                if recovered || retry {
                    view.set_visible(visible);
                }
                if focus {
                    view.focus();
                }
                self.ui_dirty |= recovered || retry;
            }
            None => {
                tab.url = url.clone();
                tab.pending_url = Some(url);
                tab.retry_url = None;
                tab.crashed = false;
                tab.loading = true;
                #[cfg(windows)]
                tab.popup.take();
                self.ensure_webview(id);
                self.ui_dirty = true;
            }
        }
    }

    fn reload_active(&mut self) {
        let Some(id) = self.active else { return };
        let minimized = self.minimized;
        let Some(tab) = self.tab_mut(id) else { return };
        if !tab.crashed && let Some(url) = tab.retry_url.clone() {
            self.navigate_active(url);
            return;
        }
        if let Some(view) = &tab.view {
            if !tab.crashed {
                #[cfg(target_os = "macos")]
                if !view.has_committed_page() && !tab.loading {
                    let url = tab.url.clone();
                    self.navigate_active(url);
                    return;
                }
                if view.try_reload().is_err() {
                    let url = tab.url.clone();
                    self.navigate_active(url);
                }
                return;
            }
            // Reloading in place preserves the view's native history and popup relationship.
            view.resume();
            if view.try_reload().is_ok() {
                view.set_visible(!minimized);
                tab.crashed = false;
                tab.loading = true;
                tab.suspended = false;
                self.ui_dirty = true;
                self.focus_content();
                return;
            }
        }
        if tab.creating {
            return;
        }
        if let Some(view) = tab.view.take() {
            view.close();
            tab.reset_view();
        }
        tab.prepare_retry();
        self.ensure_webview(id);
        self.ui_dirty = true;
    }

    /// Pull the latest URL, title, history state, sound and favicon from a tab's webview.
    fn refresh_tab(&mut self, id: TabId) {
        let Some(tab) = self.tab_mut(id) else { return };
        if tab.crashed {
            return;
        }
        let Some(view) = tab.view.clone() else { return };
        let s = view.state();
        let (page_changed, controls_changed) = tab.apply_state(s);
        let new_visit = tab.url != tab.recorded_url;
        if !page_changed && !new_visit {
            self.ui_dirty |= controls_changed;
            return;
        }
        let page = tab.page();
        if new_visit {
            tab.recorded_url = tab.url.clone();
        }
        // The sign-in tab's addresses carry sign-in codes: never in history.
        if !self.agent.is_signin_tab(id) {
            if new_visit {
                self.library.record_visit(page, now_secs());
                self.library_changed("history");
            } else {
                self.library.update_page(&page);
            }
        }
        if self.active == Some(id) {
            self.update_window_title();
        }
        self.ui_dirty = true;
    }

    fn read_tab_background(&self, id: TabId) {
        let Some((key, view)) = self.tab(id).filter(|t| !matches!(t.url.as_str(), SETTINGS_URL | LIBRARY_URL | NEW_TAB_URL))
            .and_then(|t| Some((t.view_id?, t.view.as_ref()?))) else { return };
        view.eval_with_result(BACKGROUND_SCRIPT, id, move |id, css| key.event(Event::TabBackground(id, css)));
    }

    fn set_tab_background(&mut self, id: TabId, color: Rgb) {
        let visible = self.visible_tabs().contains(&id)
            && self.split_preview().is_none_or(|(source, _)| source == id);
        let Some(tab) = self.tab_mut(id) else { return };
        if tab.background == color { return; }
        tab.background = color;
        if let Some(v) = &tab.view {
            v.set_background(color);
        }
        let pane = tab.pane;
        if visible {
            self.host.set_pane_color(pane, color);
        }
    }

    fn run(&mut self, cmd: Command) {
        if self.command_open && (self.command_mode.is_dialog() || self.command_mode == CommandMode::Appearance) {
            // Escape can arrive as a native shortcut while a task is running.
            if matches!(cmd, Command::StopAgent) {
                self.close_command_bar(true);
            }
            return;
        }
        if self.split_preview().is_some() {
            self.close_command_bar(false);
        }
        match cmd {
            Command::NewTab => self.open_command_bar(CommandMode::NewTab),
            Command::CloseTab => {
                if let Some(id) = self.active {
                    self.close_tab(id);
                }
            }
            Command::ReopenClosedTab => {
                if let Some(index) = self.closed.iter().rposition(|(space, _)| *space == self.space) {
                    let (_, url) = self.closed.remove(index);
                    self.library.unarchive(&url);
                    self.open_tab(url, true, None);
                }
            }
            Command::EditAddress => self.open_command_bar(CommandMode::Current),
            Command::CopyTabUrl => {
                if let Some(tab) = self.active.and_then(|id| self.tab(id))
                    && !tab.url.is_empty() && tab.url != NEW_TAB_URL
                    && let Err(error) = platform::copy_text(&tab.url)
                {
                    log(&format!("Could not copy the tab address: {error}"));
                }
            }
            Command::Settings => self.open_settings(),
            // These go through the current space's tabs, in sidebar order.
            Command::NextTab | Command::PrevTab => {
                let order = self.space_order(self.space);
                let n = order.len();
                if let (Some(i), true) = (self.active.and_then(|a| order.iter().position(|&t| t == a)), n > 1) {
                    let j = if matches!(cmd, Command::NextTab) { (i + 1) % n } else { (i + n - 1) % n };
                    self.activate(order[j]);
                    self.focus_content();
                }
            }
            Command::SelectTab(i) => {
                let order = self.space_order(self.space);
                let target = if i == usize::MAX { order.last() } else { order.get(i) };
                if let Some(&id) = target {
                    self.activate(id);
                    self.focus_content();
                }
            }
            Command::ToggleBookmark => {
                if let Some(page) = self.active.and_then(|id| self.tab(id)).map(Tab::page) {
                    self.library.toggle_bookmark(page);
                    self.library_changed("bookmarks");
                    self.ui_dirty = true;
                }
            }
            Command::ToggleSplit => self.toggle_split(),
            Command::SelectSpace(i) => {
                if let Some(space) = self.spaces.get(i).map(|s| s.id) {
                    self.switch_space(space);
                }
            }
            Command::Reload => self.reload_active(),
            Command::Back => {
                if let Some(view) = self.active_view() {
                    view.back();
                }
            }
            Command::Forward => {
                if let Some(view) = self.active_view() {
                    view.forward();
                }
            }
            Command::ZoomIn | Command::ZoomOut | Command::ResetZoom => {
                if let Some(view) = self.active_view() {
                    let zoom = match cmd {
                        Command::ResetZoom => 1.0,
                        _ => step_page_zoom(view.page_zoom(), matches!(cmd, Command::ZoomIn)),
                    };
                    view.set_page_zoom(zoom);
                }
            }
            Command::ToggleSidebar => {
                if self.fullscreen {
                    return;
                }
                if self.sidebar_docked {
                    self.set_sidebar(false, false);
                    self.focus_content();
                } else {
                    // Pinning a slid-out sidebar leaves it where it is.
                    self.set_sidebar(true, false);
                }
            }
            Command::ToggleFullscreen => {
                let on = !self.fullscreen;
                self.set_fullscreen(on);
            }
            Command::ToggleAgent => self.toggle_agent(),
            Command::AskSelection => self.ask_selection(),
            Command::StopAgent => self.agent_escape(),
        }
    }

    // ---------------------------------------------------------------- focus

    /// The window itself got focus (it was activated, e.g. by a click on the page or the
    /// sidebar). If the command bar was open, the user has moved on from it.
    pub fn on_window_focus(&mut self) {
        if self.command_shown {
            if self.editor.choosing || self.defer_split_menu_dismissal() {
                return;
            }
            self.close_command_bar(false);
            self.flush_ui_state();
        }
        // Back after a notification that couldn't be clicked (a flashing taskbar button, a
        // bouncing Dock icon): show that task.
        if let Some(task) = self.agent.attention.take() {
            self.on_notification_click(task);
            self.flush_ui_state();
            return;
        }
        self.focus_content();
    }

    pub fn focus_content(&mut self) {
        if self.command_shown {
            if let Some(c) = &self.command {
                c.focus();
            }
            return;
        }
        let Some(tab) = self.active.and_then(|id| self.tab(id)) else { return };
        if tab.crashed {
            if let Some(toolbar) = &self.toolbars[self.pane_index(tab.id)] {
                toolbar.focus();
            }
            return;
        }
        let (id, view) = (tab.id, tab.view.clone());
        if let Some(v) = view {
            // Not the user clicking into the page (see `on_tab_focused_for_agent`).
            self.note_focus_by_us(id);
            v.focus();
        }
    }

    // ---------------------------------------------------------------- window

    fn sidebar_width(&self, client_width: i32) -> i32 {
        let width = effective_sidebar_width(client_width, self.sidebar_width_dip, |dip| self.host.scale(dip));
        if self.agent.open {
            // Recover the preferred tab width when the agent closes or the window grows.
            width.min((client_width - self.host.scale(AGENT_MIN_DIP + CONTENT_MIN_WIDTH_DIP)).max(self.host.scale(144)))
        } else {
            width
        }
    }

    fn sidebar_reveal(&self) -> f32 {
        self.slide.as_ref().map_or_else(|| self.sidebar_reveal_target(), |slide| slide.current)
    }

    fn toolbar_start_inset(&self, pane: usize) -> i32 {
        if self.fullscreen || self.first_pane() != pane {
            return 0;
        }
        let rc = self.host.client_rect();
        let docked = if self.sidebar_docked { self.sidebar_width(rc.width()) } else { 0 };
        let docked_dip = if docked == 0 { PAGE_GUTTER_DIP } else { docked * 100 / self.host.scale(100) };
        (TOOLBAR_FIXED_LEFT_DIP - docked_dip).max(0)
    }

    /// Where the page card goes, in window client coordinates.
    fn content_rect(&self) -> Rect {
        let rc = self.host.client_rect();
        if self.fullscreen {
            return rc;
        }
        let docked = if self.sidebar_docked { self.sidebar_width(rc.width()) } else { 0 };
        let gutter = self.host.scale(PAGE_GUTTER_DIP);
        let left = (rc.left + docked.max(gutter)).min(rc.right);
        let top = self.sidebar_top(rc.height());
        let right = (rc.right - self.agent_panel_width().max(gutter)).max(left);
        Rect { left, top, right, bottom: (rc.bottom - gutter).max(top) }
    }

    /// The preview is a layout change only. The saved pair and active tab stay in place.
    fn split_preview(&self) -> Option<(TabId, SplitSide)> {
        match self.command_mode {
            CommandMode::SplitPreview(source, side) if self.command_open => Some((source, side)),
            _ => None,
        }
    }

    /// The two card panes, in window client coordinates. The second is empty unless a split
    /// is on screen; in full screen only the active side shows, filling it.
    fn pane_rects(&self) -> [Rect; 2] {
        let full = self.content_rect();
        if self.split_preview().is_some() {
            let mut rects = self.split_card_rects(full, SPLIT_EVEN_RATIO);
            // Keep the source webview in its native pane, moving the pane to the chosen side.
            if self.first_pane() == 1 {
                rects.swap(0, 1);
            }
            return rects;
        }
        let Some(split) = self.split_shown() else {
            return [full, Rect::default()];
        };
        if self.fullscreen {
            let mut rects = [Rect::default(); 2];
            rects[usize::from(self.active == Some(split.right))] = full;
            return rects;
        }
        self.split_card_rects(full, split.ratio)
    }

    fn split_card_rects(&self, full: Rect, ratio: u16) -> [Rect; 2] {
        split_rects(full, self.host.scale(SPLIT_DIVIDER_DIP), self.host.scale(SPLIT_MIN_PANE_DIP), ratio)
    }

    fn split_geometry(&self, rects: [Rect; 2]) -> Option<SplitGeometry> {
        if self.minimized || self.split_preview().is_some() {
            return None;
        }
        let line = split_divider(rects)?;
        let full = Rect { right: rects[1].right, ..rects[0] };
        Some(SplitGeometry { full, line, minimum: self.host.scale(SPLIT_MIN_PANE_DIP), ratio: self.split_shown()?.ratio })
    }

    fn resize_split(&mut self, action: SplitResize) {
        let Some(geometry) = self.split_geometry(self.pane_rects()) else {
            self.split_drag = None;
            return;
        };
        match split_resize_change(&mut self.split_drag, geometry, action, platform::LIVE_SPLIT_RESIZE) {
            Some(SplitResizeChange::Divider(line)) => self.host.move_split_divider(line),
            Some(SplitResizeChange::Ratio(ratio)) => {
                if let Some(split) = &mut self.split {
                    split.ratio = ratio;
                    let right = split.right;
                    self.layout();
                    // The right card's origin moved. Keep its webview popups and IME positioned.
                    if let Some(view) = &self.toolbars[1] {
                        view.notify_parent_moved();
                    }
                    if let Some(view) = self.tab(right).and_then(|tab| tab.view.as_ref()) {
                        view.notify_parent_moved();
                    }
                }
            }
            None => {}
        }
    }

    /// The physical pane on the left, which can change while the split picker is open.
    fn first_pane(&self) -> usize {
        self.split_preview().map_or(0, |(source, side)| usize::from(self.pane_index(source) == side.index()))
    }

    /// The rightmost toolbar holds the window buttons when the agent is closed.
    fn last_pane(&self) -> usize {
        if self.split_preview().is_some() {
            return 1 - self.first_pane();
        }
        usize::from(self.split_shown().is_some() && !self.fullscreen)
    }

    fn agent_panel_width(&self) -> i32 {
        if !self.agent.open || self.fullscreen {
            return 0;
        }
        let width = self.host.client_rect().width();
        let left = if self.sidebar_docked { self.sidebar_width(width) } else { self.host.scale(PAGE_GUTTER_DIP) };
        let split = self.split_preview().is_some() || self.split_shown().is_some();
        agent_width(width - left, self.host.scale(self.agent.width_dip), split, |dip| self.host.scale(dip))
    }

    /// Keep the closed panel parked beyond the window so it retains its rendered contents.
    fn agent_rect(&self) -> Rect {
        let rc = self.host.client_rect();
        let width = self.agent_panel_width();
        let left = if width == 0 { rc.right } else { rc.right - width };
        let right = if width == 0 { left + self.host.scale(self.agent.width_dip) } else { rc.right };
        Rect { left, top: self.sidebar_top(rc.height()), right, bottom: rc.bottom }
    }

    /// Height of the toolbar at the top of each card; none in full screen.
    fn toolbar_height(&self) -> i32 {
        if self.fullscreen { 0 } else { self.host.scale(TOOLBAR_HEIGHT_DIP) }
    }

    /// Bounds for a tab's webview, relative to its pane and below the card's toolbar.
    fn tab_bounds(&self, id: TabId) -> Rect {
        let pane = self.pane_index(id);
        let r = self.pane_rects()[pane];
        let top = self.toolbar_height().min(r.height().max(0));
        let mut b = Rect { left: 0, top, right: r.width(), bottom: r.height() };
        if self.split_preview().is_some_and(|(source, _)| source != id) {
            // Keep the previous companion rendering just outside its pane during the preview.
            b.left += r.width();
            b.right += r.width();
        }
        b
    }

    /// The sidebar's place. A slid-out sidebar uses exactly the same spot as the docked one,
    /// so nothing in it moves when you pin it with the toggle button. A hidden one waits
    /// just off the left edge, still rendering, so it can slide back without a blank frame.
    fn sidebar_rect(&self) -> Rect {
        let rc = self.host.client_rect();
        let w = self.sidebar_width(rc.width());
        let top = self.sidebar_top(rc.height());
        let visible = (self.sidebar_reveal() * w as f32).round() as i32;
        let x = rc.left + if self.fullscreen { -w } else { visible - w };
        Rect { left: x, top, right: x + w, bottom: rc.bottom }
    }

    /// The thin strip above the sidebar left for resizing the window (none when it can't be).
    fn sidebar_top(&self, client_height: i32) -> i32 {
        if self.maximized || self.fullscreen { 0 } else { self.host.scale(platform::TOP_RESIZE_DIP).min(client_height) }
    }

    /// Docking changes the page and all of its native child surfaces in one layout.
    /// Only a peek moves independently over the existing page.
    fn set_sidebar(&mut self, docked: bool, peek: bool) {
        let from = self.sidebar_reveal();
        let docked_changed = self.sidebar_docked != docked;
        self.sidebar_docked = docked;
        self.peek = peek;
        self.peek_left_at = None;
        let to = self.sidebar_reveal_target();
        if docked_changed {
            self.slide = None;
            #[cfg(windows)]
            if !docked {
                self.cover_page_resize_edge();
            } else {
                // A rapid reversal must not leave the old expansion mask over the new card.
                self.host.kill_timer(TIMER_PAGE_RESIZE_EDGE);
                self.host.uncover_page_resize_edge();
            }
        } else if from != to || self.slide.is_some() {
            // A reversal starts from the last position we actually laid out.
            if self.slide.is_none() {
                self.host.request_animate();
            }
            self.slide = Some(Slide::new(Instant::now(), from, to));
        }
        self.layout();
        self.ui_dirty = true;
        if docked_changed {
            for id in self.visible_tabs() {
                self.read_tab_background(id);
            }
            self.peek_armed = docked;
            self.update_peek_timer();
            self.send_settings();
        }
    }

    fn sidebar_reveal_target(&self) -> f32 {
        if self.sidebar_docked || self.peek { 1.0 } else { 0.0 }
    }

    #[cfg(windows)]
    fn cover_page_resize_edge(&self) {
        if self.minimized || self.fullscreen || self.agent.open {
            return;
        }
        let pane = self.last_pane();
        let Some(tab) = self.pane_tab(pane).and_then(|id| self.tab(id)).filter(|tab| tab.view.is_some()) else { return };
        let card = self.pane_rects()[pane];
        let top = card.top + self.toolbar_height();
        let width = self.host.scale(4);
        if card.bottom > top && card.width() >= width && width > 0 {
            let edge = Rect { left: card.right - width, top, right: card.right, bottom: card.bottom };
            self.host.cover_page_resize_edge(edge, tab.background);
            self.host.set_timer(TIMER_PAGE_RESIZE_EDGE, 85);
        }
    }

    /// One frame of the slide, paced by the screen so it moves on every refresh.
    pub fn animate(&mut self) {
        let Some(slide) = &mut self.slide else { return };
        let finished = self.minimized || slide.advance(Instant::now());
        if finished {
            self.slide = None;
        }
        if !self.minimized {
            self.host.move_sidebar_overlay(self.sidebar_rect());
            self.sync_scenery();
        }
        if !finished {
            self.host.request_animate();
        }
    }

    // WebView2 resizes its child windows separately from the native pane batch.
    // On expansion, prepare the wider surface while it is still clipped. On
    // contraction, clip the old surface first so the parent's background cannot
    // show through between the child resize and the pane move.
    fn fit_child(view: &View, current: &mut Rect, next: Rect, after_move: &mut Vec<(View, Rect)>) {
        if *current == next { return; }
        if cfg!(windows) && next.width() < current.width() && next.height() == current.height() {
            after_move.push((view.clone(), next));
        } else {
            view.set_bounds(next);
        }
        *current = next;
    }

    fn layout(&mut self) {
        let rects = self.pane_rects();
        let geometry = self.split_geometry(rects);
        if self.split_drag.is_some_and(|drag| !geometry.is_some_and(|geometry| drag.fits(geometry))) {
            self.split_drag = None;
        }
        let divider = geometry.map(|geometry| self.split_drag.and_then(|drag| drag.preview).unwrap_or(geometry.line));
        // Outgoing tabs held on screen only cover the incoming ones while nothing moves.
        if self.swap_pending.is_some() && (self.minimized || rects != self.retiring_rects) {
            self.finish_swap();
        }
        if self.minimized {
            return;
        }
        let radius = if !self.fullscreen {
            self.host.scale(PAGE_CORNER_RADIUS_DIP)
        } else { 0 };
        let corners = page_corners(rects, self.toolbar_height(), radius);
        let sidebar = self.sidebar_rect();
        let preview_source = self.split_preview().map(|(source, _)| source);
        let visible = self.visible_tabs();
        let bounds: Vec<Rect> = visible.iter().map(|&id| self.tab_bounds(id)).collect();
        let show_split_pane = rects[1].right > rects[1].left;
        let split_pane_change = (show_split_pane != self.split_pane_shown).then_some(show_split_pane);
        self.split_pane_shown = show_split_pane;
        let mut after_move = Vec::new();
        for (&id, &b) in visible.iter().zip(&bounds) {
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { continue };
            if let Some(v) = &tab.view {
                Self::fit_child(v, &mut tab.bounds, b, &mut after_move);
            }
            if preview_source.is_none_or(|source| source == id) {
                self.host.set_pane_color(tab.pane, tab.background);
            }
        }
        if let Some(source) = preview_source {
            self.host.set_pane_color(1 - self.pane_index(source), self.navigation_background(self.space, NEW_TAB_URL));
        }
        self.place_toolbars(&rects, &mut after_move);
        let width = self.host.scale(SIDEBAR_TOGGLE_WIDTH_DIP);
        let height = self.host.scale(SIDEBAR_TOGGLE_HEIGHT_DIP);
        let top = sidebar.top + (self.host.scale(TOOLBAR_HEIGHT_DIP) - height) / 2;
        let left = if self.sidebar_toggle_ready && !self.fullscreen {
            self.host.scale(SIDEBAR_TOGGLE_LEFT_DIP)
        } else {
            -width
        };
        let toggle = Rect { left, top, right: left + width, bottom: top + height };
        if let Some(view) = &self.sidebar_toggle {
            view.set_bounds(Rect { left: 0, top: 0, right: width, bottom: height });
        }
        self.layout_sidebar_view(sidebar);
        self.update_sidebar_toggle();
        if let Some(edges) = self.editor.frame.gutters(self.host.client_rect(), self.host.scale(1000)) {
            self.host.set_frame_scene(edges);
        }
        self.host.move_panes(rects, split_pane_change, divider, ChromeLayout {
            sidebar, toggle, agent: self.agent_rect(), page_corners: corners, color: self.chrome_color(),
            corner_pixels: corners.map(|rect| self.editor.frame.raster(rect)),
        });
        for (view, bounds) in after_move {
            view.set_bounds(bounds);
        }
        self.place_agent();
        self.place_command_bar();
        self.sync_scenery();
    }

    fn layout_sidebar_view(&mut self, sidebar: Rect) {
        let Some(ui) = &self.ui else { return };
        // Keep the sidebar's backing pixels available as its native pane clips to the drag width.
        // Resizing the WebView on every pointer sample can expose a white renderer edge.
        let backing_width = self.host.scale(SIDEBAR_MAX_DIP);
        let backing_size = (backing_width, sidebar.height());
        if backing_size != self.sidebar_size {
            self.sidebar_size = backing_size;
            ui.set_bounds(Rect { left: 0, top: 0, right: backing_width, bottom: sidebar.height() });
        }
        let width = (sidebar.width(), backing_width);
        if self.ui_ready && self.sidebar_width_sent != Some(width) {
            self.sidebar_width_sent = Some(width);
            let fraction = f64::from(width.0) / f64::from(backing_width);
            ui.post_json(&json!({ "type": "sidebarWidth", "fraction": fraction }).to_string());
        }
    }

    /// Each card's toolbar along its top. They never hide (that would drop their picture):
    /// in full screen they wait just above their card, out of sight. A card that isn't shown
    /// keeps its toolbar at the size a split's side would have, ready for when one shows.
    fn place_toolbars(&mut self, rects: &[Rect; 2], after_move: &mut Vec<(View, Rect)>) {
        let height = self.host.scale(TOOLBAR_HEIGHT_DIP);
        let top = if self.fullscreen { -height } else { 0 };
        let split_rects = self.split_card_rects(self.content_rect(), self.split.map_or(SPLIT_EVEN_RATIO, |split| split.ratio));
        for (pane, r) in rects.iter().enumerate() {
            let width = if r.right > r.left { r.width() } else { split_rects[pane].width() };
            let b = Rect { left: 0, top, right: width.max(0), bottom: top + height };
            if let Some(v) = &self.toolbars[pane] {
                Self::fit_child(v, &mut self.toolbar_bounds[pane], b, after_move);
            }
        }
    }

    pub fn on_resize(&mut self) {
        let minimized = self.host.is_minimized();
        let maximized = self.host.is_maximized();
        if maximized != self.maximized {
            self.maximized = maximized;
            self.ui_dirty = true;
        }
        if minimized != self.minimized {
            self.minimized = minimized;
            self.update_peek_timer();
            if minimized {
                self.close_command_bar(false);
                self.finish_swap();
            }
            // Hidden webviews stop rendering, which saves CPU and battery while minimized.
            for id in self.visible_tabs() {
                if let Some(v) = self.tab(id).filter(|t| !t.crashed).and_then(|t| t.view.as_ref()) {
                    v.set_visible(!minimized);
                }
            }
        }
        self.layout();
        // Called straight from the window's resize event, outside the event queue, so push
        // state here.
        self.flush_ui_state();
    }

    /// Tracking-area and native frame events can reveal the sidebar before the next poll.
    pub fn on_mouse_move(&mut self, x: i32) {
        if !self.sidebar_docked && !self.peek && !self.fullscreen && !self.command_open
            && !self.minimized && self.peek_armed && (0..self.host.scale(PEEK_EDGE_DIP)).contains(&x)
            && !self.host.left_button_down()
        {
            self.set_peek(true);
            self.flush_ui_state();
        }
    }

    fn set_peek(&mut self, on: bool) {
        if self.sidebar_docked || self.peek == on || self.fullscreen {
            return;
        }
        if !on {
            self.peek_armed = false;
        }
        self.set_sidebar(false, on);
    }

    fn update_peek_timer(&self) {
        if self.sidebar_docked || self.fullscreen || self.minimized {
            self.host.kill_timer(TIMER_PEEK);
        } else {
            self.host.set_timer(TIMER_PEEK, PEEK_TICK_MS);
        }
    }

    /// Check the edge even when a page webview covers it, and dismiss a peek when the mouse leaves.
    fn peek_tick(&mut self) {
        let (x, y) = self.host.cursor_pos();
        let rc = self.host.client_rect();
        let in_height = y >= 0 && y < rc.bottom;
        let edge = self.host.scale(PEEK_EDGE_DIP);
        if self.peek {
            let slack = self.host.scale(6);
            let over_sidebar = x >= -slack && x < self.sidebar_width(rc.width()) + slack && y >= -slack && y < rc.bottom + slack;
            if (over_sidebar && self.host.window_active()) || self.host.left_button_down() || self.command_open {
                self.peek_left_at = None;
            } else if self.peek_left_at.get_or_insert_with(Instant::now).elapsed() >= PEEK_LINGER {
                self.set_peek(false);
            }
        } else if !self.peek_armed {
            self.peek_armed = !(in_height && (0..2 * edge).contains(&x));
        } else if in_height && self.host.window_active() {
            self.on_mouse_move(x);
        }
    }

    fn window_action(&self, action: WindowAction) {
        WINDOW_ACTIONS.with(|a| a.borrow_mut().push(action));
    }

    pub fn on_move(&mut self) {
        // Keeps dropdowns, tooltips and IME windows positioned correctly.
        for v in [&self.ui, &self.sidebar_toggle, &self.command].into_iter().chain(&self.toolbars).chain(&self.agent.views).flatten() {
            v.notify_parent_moved();
        }
        for id in self.visible_tabs() {
            if let Some(v) = self.tab(id).and_then(|t| t.view.as_ref()) {
                v.notify_parent_moved();
            }
        }
        if self.command_shown {
            self.place_command_bar();
        }
        self.place_agent();
    }

    fn update_window_title(&self) {
        let title = match self.active.and_then(|id| self.tab(id)) {
            Some(t) if !t.title.is_empty() && t.url != NEW_TAB_URL => t.title.clone(),
            _ => "New Tab".to_string(),
        };
        self.host.set_title(&title);
    }

    fn on_fullscreen_changed(&mut self, id: TabId) {
        let Some(view) = self.tab(id).and_then(|tab| tab.view.as_ref()) else { return };
        let Some(on) = view.contains_fullscreen() else { return };
        if self.active != Some(id) {
            // The outgoing page's asynchronous exit must never reselect it.
            if !on {
                return;
            }
            if !self.visible_tabs().contains(&id) {
                view.exit_fullscreen();
                return;
            }
            self.active = Some(id);
            self.remember_active();
            self.update_window_title();
        }
        self.set_fullscreen(on);
    }

    fn set_fullscreen(&mut self, on: bool) {
        // WebKit can present a video in its own window while our window is still windowed.
        if !on && let Some(view) = self.active_view() {
            view.exit_fullscreen();
        }
        if on == self.fullscreen {
            return;
        }
        if on {
            self.close_command_bar(false);
        }
        let before = self.visible_tabs();
        self.fullscreen = on;
        self.update_peek_timer();
        if on {
            self.peek = false;
            self.slide = None;
        }
        self.host.set_fullscreen(on);
        // In split view only one side goes full screen.
        self.sync_views(&before);
    }

    // ---------------------------------------------------------------- memory

    /// Freeze background tabs that have been idle for a while. A suspended tab keeps its
    /// page in memory but stops running script and timers, and the engine can trim its
    /// memory further; it resumes instantly when shown again.
    pub fn on_timer(&mut self, timer_id: TimerId) {
        match timer_id {
            performance::TIMER_BACKGROUND => self.drain_background(),
            TIMER_SUSPEND => {
                self.sample_resources();
                self.suspend_idle_tabs();
                self.archive_idle_tabs();
                self.close_finished_agent_tabs();
            }
            TIMER_PEEK => self.peek_tick(),
            TIMER_SPLIT_MENU_DISMISS => self.split_menu_dismiss_tick(),
            TIMER_ARC_IMPORT => self.apply_arc_batch(),
            TIMER_SESSION => {
                if self.archived_flash.is_some_and(|(_, at)| at.elapsed() >= ARCHIVED_FLASH) {
                    self.archived_flash = None;
                    self.ui_dirty = true;
                }
                self.queue_session();
                self.agent.save_chats(false);
                if self.library.dirty && self.library_saved_at.elapsed() >= LIBRARY_SAVE_EVERY {
                    self.queue_library();
                }
                self.refresh_storage_error();
            }
            // These should rarely fire: each means a page never said it had drawn.
            TIMER_PRESENT => {
                log("command bar: no \"present\" from its page in time; showing it anyway");
                self.show_command_bar();
            }
            #[cfg(windows)]
            TIMER_PAGE_RESIZE_EDGE => {
                self.host.kill_timer(TIMER_PAGE_RESIZE_EDGE);
                self.host.uncover_page_resize_edge();
            }
            TIMER_SWAP => {
                log("tab swap: the incoming tab never said it had drawn; taking the outgoing one away");
                self.finish_swap();
            }
            TIMER_AGENT => self.agent_tick(),
            TIMER_POINTER => self.pointer_tick(),
            TIMER_UPDATE => {
                self.host.set_timer(TIMER_UPDATE, UPDATE_INTERVAL_MS);
                self.updater.check(false);
            }
            voice_run::TIMER_VOICE => self.voice_tick(),
            agent_run::TIMER_ROUTINES => self.routines_tick(),
            _ => {}
        }
        // Called straight from the timer, outside the event queue.
        self.flush_ui_state();
    }

    fn suspend_idle_tabs(&mut self) {
        let now = Instant::now();
        let mut keep = self.visible_tabs();
        keep.extend(self.retiring.iter().map(|r| r.id));
        // A task's tabs keep running while it works in them.
        keep.extend(self.agent.held_tabs());
        let mut delay = self.suspend_after;
        if self.performance.prefs.policy().adaptive_resources {
            delay = delay.min(Duration::from_secs(if self.performance.constrained { 30 } else { 120 }));
        }
        for id in suspendable(&self.tabs, now, delay, &keep) {
            let Some(tab) = self.tab_mut(id) else { continue };
            let (Some(v), Some(key)) = (&tab.view, tab.view_id) else { continue };
            if !tab.crashed {
                tab.suspending = v.try_suspend(key);
            }
        }
    }

    /// Agent tabs whose task ended `AGENT_TAB_LINGER` ago close quietly (unless a task works in
    /// them again, or the user is looking at one: it goes once they look away).
    fn close_finished_agent_tabs(&mut self) {
        let mut keep = self.visible_tabs();
        keep.extend(self.agent.held_tabs());
        for id in expired_agent_tabs(&self.tabs, Instant::now(), &keep) {
            self.remove_tab(id, false);
        }
    }

    /// Keep tabs a task holds rendering while they're off screen: shown, but placed just
    /// outside their card (like the closed agent panel), at the
    /// normal memory level. Chromium (and WebKit) then treat the page as visible, so it keeps
    /// painting, running timers and answering screenshots. Tabs a task let go of go back to
    /// being hidden.
    pub(super) fn park_agent_tabs(&mut self) {
        if self.minimized {
            return;
        }
        let held = self.agent.held_tabs();
        let mut shown = self.visible_tabs();
        shown.extend(self.retiring.iter().map(|r| r.id));
        let (park, unpark) = park_changes(&self.tabs, &held, &shown, |t| t.view.is_some());
        for id in park {
            let b = self.park_bounds(id);
            let Some(tab) = self.tab_mut(id) else { continue };
            let Some(v) = tab.view.clone() else { continue };
            if tab.bounds != b {
                v.set_bounds(b);
                tab.bounds = b;
            }
            if !tab.parked {
                tab.parked = true;
                v.set_visible(true);
                v.set_memory_target(true);
            }
        }
        for id in unpark {
            let on_screen = shown.contains(&id);
            let Some(tab) = self.tab_mut(id) else { continue };
            tab.parked = false;
            if let Some(v) = tab.view.as_ref().filter(|_| !on_screen) {
                v.set_visible(false);
                v.set_memory_target(false);
            }
        }
    }

    /// Where a parked tab goes: just right of its card. A user's tab handed to a background
    /// task keeps its viewport so its page layout and pointer coordinates remain usable.
    fn park_bounds(&self, id: TabId) -> Rect {
        let pane = self.pane_index(id);
        let r = self.pane_rects()[pane];
        let card = self.tab_bounds(id);
        let kept = self.tab(id).filter(|tab| {
            tab.owner.is_none() && tab.bounds.width() > 0 && tab.bounds.height() > 0
                && self.agent.holder(id).and_then(|task| self.agent.task(task)).is_some_and(|task| task.background)
        });
        let (w, h) = kept.map_or_else(
            || (card.width().max(self.host.scale(PARK_MIN_DIP.0)), card.height().max(self.host.scale(PARK_MIN_DIP.1))),
            |tab| (tab.bounds.width(), tab.bounds.height()),
        );
        let left = r.width().max(0) + 1;
        Rect { left, top: card.top, right: left + w, bottom: card.top + h }
    }

    /// Open a tab for a background task: in its space's Agent group, behind the scenes, muted.
    pub(super) fn open_agent_tab(&mut self, url: String, task: TaskId, space: SpaceId, profile: Option<ProfileId>) -> TabId {
        let id = self.add_tab(url, String::new(), String::new(), false);
        let tab = self.tabs.last_mut().expect("just added");
        tab.loading = true;
        tab.owner = Some(task);
        tab.profile = profile;
        tab.space = if self.spaces.iter().any(|s| s.id == space) { space } else { self.space };
        self.start_background(id);
        id
    }

    /// "Keep this tab": an agent tab becomes one of today's tabs (top of the list).
    fn keep_tab(&mut self, id: TabId) {
        if self.tab(id).is_some_and(|t| t.owner.is_some()) {
            self.move_tab(id, 0, Some(false));
        }
    }

    // ---------------------------------------------------------------- session

    fn queue_session(&mut self) {
        let (r, maximized) = self.host.placement();
        let maximized = maximized || self.maximized;
        let mut hash = session_hash(&self.tabs, &self.spaces, self.split, self.space, &self.profiles);
        (r, maximized, self.sidebar_width_dip, self.sidebar_docked, self.interface_font_scale).hash(&mut hash);
        self.editor.presets.hash(&mut hash);
        self.performance.prefs.hash(&mut hash);
        let revision = hash.finish();
        if self.submitted_session == Some(revision) {
            return;
        }
        let mut value = session_snapshot(&self.tabs, &self.spaces, self.split, self.space, &self.profiles);
        value.presets = self.editor.presets.clone();
        value.sidebar_width = Some(self.sidebar_width_dip);
        value.sidebar_docked = Some(self.sidebar_docked);
        value.interface_font_scale = Some(self.interface_font_scale);
        value.performance = self.performance.prefs.clone();
        value.window = Some(([r.left, r.top, r.right, r.bottom], maximized));
        self.writer.session(value);
        self.submitted_session = Some(revision);
    }

    fn queue_library(&mut self) {
        if self.library.dirty {
            self.writer.library(self.library.clone());
            self.library.dirty = false;
            self.library_saved_at = Instant::now();
        }
    }

    fn refresh_storage_error(&mut self) {
        let error = self.writer.error();
        if self.storage_error != error {
            self.storage_error = error;
            self.send_settings();
        }
    }

    fn flush_storage(&mut self) -> Result<(), String> {
        self.queue_session();
        self.queue_library();
        let result = self.writer.flush();
        self.refresh_storage_error();
        result
    }

    fn prepare_storage_for_quit(&mut self) -> Result<(), String> {
        self.flush_storage()?;
        if self.settings.applying_arc() {
            return Err("Arc import is still in progress.".into());
        }
        Ok(())
    }

    fn close_all(mut self) {
        for r in self.retiring.iter().chain(&self.closing).filter(|r| r.close) {
            r.view.close();
        }
        for tab in &self.tabs {
            if let Some(v) = &tab.view {
                v.close();
            }
        }
        self.close_ui();
    }

    // ---------------------------------------------------------------- helpers

    fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn active_view(&self) -> Option<View> {
        self.active.and_then(|id| self.tab(id)).and_then(|t| t.view.clone())
    }
}

pub fn log(msg: &str) {
    if cfg!(debug_assertions) {
        eprintln!("[browser] {msg}");
    }
}

fn fatal(msg: &str) {
    log(msg);
    platform::fatal(msg);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        Rect, SPLIT_DIVIDER_DIP, SPLIT_DIVIDER_HIT_DIP, SPLIT_EVEN_RATIO, Space, Split, SplitGeometry, SplitResize, SplitResizeChange,
        Tab, TabId, TabViewId, agent_run::AGENT_TAB_LINGER, command_bar_rects, effective_sidebar_width, expired_agent_tabs, forget_profile,
        idle_tabs, park_changes, parse_rgb, profiles::Profiles, saved_tabs, session_value, sidebar_order_matches,
        split_divider, split_hit_rect, split_rects, split_resize_change, suspendable,
    };
    use crate::session;

    /// Tabs 1..=n in space 1, last used and active `idle` ago.
    fn tabs(n: TabId, idle: Duration) -> Vec<Tab> {
        let then = Instant::now() - idle;
        (1..=n)
            .map(|id| {
                let mut t = Tab::new(id, format!("https://example.com/{id}"), String::new(), String::new(), false, 1);
                t.last_active = then;
                t.last_used = super::now_secs() - idle.as_secs();
                t
            })
            .collect()
    }

    #[test]
    fn closing_a_split_side_prefers_its_partner_and_skips_unavailable_tabs() {
        let mut all = tabs(5, Duration::ZERO);
        let order = [1, 2, 3, 4, 5];
        let next = |tabs: &[Tab], load_pinned| super::replacement_tab(tabs, 1, 2, &order, &[2, 5], load_pinned);
        assert_eq!(next(&all, true), Some(5));
        all[4].space = 2;
        assert_eq!(next(&all, true), Some(3));
        all.retain(|t| t.id < 3);
        all[0].pin = Some(all[0].page());
        assert_eq!(next(&all, true), Some(1));
        assert_eq!(next(&all, false), None);
        assert_eq!(next(&[], true), None);
    }

    #[test]
    fn state_refreshes_coalesce_without_crossing_navigation_or_view_changes() {
        use super::{Event, queue_event};
        let mut queue = std::collections::VecDeque::new();
        let a = TabViewId::new(1);
        let b = TabViewId::new(1);
        assert!(queue_event(&mut queue, a.event(Event::TabUpdated(1))));
        assert!(!queue_event(&mut queue, a.event(Event::TabUpdated(1))));
        assert!(queue_event(&mut queue, b.event(Event::TabUpdated(1))));
        assert!(queue_event(&mut queue, b.event(Event::TabLoaded(1))));
        assert!(queue_event(&mut queue, b.event(Event::TabUpdated(1))));
        assert!(queue_event(&mut queue, Event::Resize));
        assert!(!queue_event(&mut queue, Event::Resize));
        assert_eq!(queue.len(), 5);
    }

    #[test]
    fn late_suspend_cannot_freeze_a_visible_loading_or_audible_tab() {
        let mut all = tabs(4, Duration::from_secs(500));
        all[1].loading = true;
        all[2].audible = true;
        assert_eq!(suspendable(&all, Instant::now(), Duration::from_secs(20), &[1]), vec![4]);
        for tab in &mut all {
            tab.suspending = true;
            assert_eq!(tab.finish_suspend(true, tab.id == 1), tab.id != 4);
            assert_eq!(tab.suspended, tab.id == 4);
            assert!(!tab.suspending);
        }
        all[3].begin_view(TabViewId::new(4), 0);
        assert!(!all[3].suspended);
    }

    #[test]
    fn split_divider_tracks_pane_sizes_and_leaves_room_in_narrow_windows() {
        let full = Rect { left: 250, top: 4, right: 1254, bottom: 700 };
        let [left, right] = split_rects(full, SPLIT_DIVIDER_DIP, 200, 6500);
        assert_eq!((left.width(), right.width()), (650, 350));
        let line = split_divider([left, right]).unwrap();
        assert_eq!(line, Rect { left: 900, right: 904, ..full });
        assert_eq!(split_hit_rect(line, SPLIT_DIVIDER_HIT_DIP), Rect { left: 898, right: 906, ..full });

        let [left, right] = split_rects(full, SPLIT_DIVIDER_DIP, 200, 9900);
        assert_eq!((left.width(), right.width()), (800, 200));

        let narrow = Rect { right: 434, ..full };
        let [left, right] = split_rects(narrow, SPLIT_DIVIDER_DIP, 200, 1000);
        assert_eq!((left.width(), right.width()), (60, 120));
        assert!(split_divider([left, right]).is_some());
        assert_eq!(split_divider([full, Rect::default()]), None);
    }

    fn split_geometry(ratio: u16) -> SplitGeometry {
        let full = Rect { left: 250, top: 4, right: 1254, bottom: 700 };
        let minimum = 200;
        let line = split_divider(split_rects(full, SPLIT_DIVIDER_DIP, minimum, ratio)).unwrap();
        SplitGeometry { full, line, minimum, ratio }
    }

    #[test]
    fn windows_split_drag_previews_only_and_commits_the_release_position() {
        let geometry = split_geometry(SPLIT_EVEN_RATIO);
        let mut drag = None;
        let mut resize = |action| split_resize_change(&mut drag, geometry, action, false);
        // Start inside the wider hit target, just outside the painted line.
        assert_eq!(resize(SplitResize::Start(748)), None);
        for (x, left) in [(788, 790), (848, 850), (1200, 1050)] {
            let line = Rect { left, right: left + 4, ..geometry.line };
            assert_eq!(resize(SplitResize::Drag(x)), Some(SplitResizeChange::Divider(line)));
            assert_eq!(resize(SplitResize::Drag(x)), None);
        }
        assert_eq!(resize(SplitResize::Finish(948)), Some(SplitResizeChange::Ratio(7000)));
        assert_eq!(resize(SplitResize::Cancel), None);
        assert_eq!(resize(SplitResize::Drag(1000)), None);
    }

    #[test]
    fn cancel_and_return_to_start_restore_the_line_and_preserve_the_saved_ratio() {
        let geometry = split_geometry(9900);
        let mut drag = None;
        let mut resize = |action| split_resize_change(&mut drag, geometry, action, false);
        for end in [SplitResize::Cancel, SplitResize::Finish(1051)] {
            assert_eq!(resize(SplitResize::Start(1051)), None);
            assert!(matches!(resize(SplitResize::Drag(901)), Some(SplitResizeChange::Divider(_))));
            assert_eq!(resize(end), Some(SplitResizeChange::Divider(geometry.line)));
        }
        assert_eq!(resize(SplitResize::Finish(900)), None);
        assert_eq!(resize(SplitResize::Reset), Some(SplitResizeChange::Ratio(SPLIT_EVEN_RATIO)));
    }

    #[test]
    fn live_split_drag_commits_as_it_moves() {
        let mut drag = None;
        assert_eq!(split_resize_change(&mut drag, split_geometry(5000), SplitResize::Start(750), true), None);
        assert_eq!(split_resize_change(&mut drag, split_geometry(5000), SplitResize::Drag(850), true), Some(SplitResizeChange::Ratio(6000)));
        assert_eq!(split_resize_change(&mut drag, split_geometry(6000), SplitResize::Finish(950), true), Some(SplitResizeChange::Ratio(7000)));
        assert!(drag.is_none());
    }

    #[test]
    fn changing_the_window_geometry_discards_a_pending_split_drag() {
        let geometry = split_geometry(5000);
        let mut drag = None;
        split_resize_change(&mut drag, geometry, SplitResize::Start(750), false);
        split_resize_change(&mut drag, geometry, SplitResize::Drag(850), false);

        let full = Rect { right: 1054, ..geometry.full };
        let line = split_divider(split_rects(full, SPLIT_DIVIDER_DIP, geometry.minimum, geometry.ratio)).unwrap();
        let resized = SplitGeometry { full, line, ..geometry };
        assert_eq!(split_resize_change(&mut drag, resized, SplitResize::Finish(850), false), Some(SplitResizeChange::Divider(line)));
        assert!(drag.is_none());
    }

    #[test]
    fn docked_sidebar_leaves_room_for_split_cards_and_recovers_its_preferred_width() {
        let preferred_dip = 420;
        for dpi in [96, 120, 144] {
            let scale = |dip| dip * dpi / 96;
            let client_width = scale(480);
            let width = effective_sidebar_width(client_width, preferred_dip, scale);
            assert_eq!(width, scale(200));
            let content = Rect { left: width, top: scale(4), right: client_width, bottom: scale(320) };
            let divider = scale(SPLIT_DIVIDER_DIP);
            let [left, right] = split_rects(content, divider, scale(200), SPLIT_EVEN_RATIO);
            assert_eq!(left.width() + right.width(), scale(280) - divider);
            assert!(left.width().abs_diff(right.width()) <= 1);
            assert_eq!(effective_sidebar_width(scale(600), preferred_dip, scale), scale(320));
            assert_eq!(effective_sidebar_width(scale(700), preferred_dip, scale), scale(preferred_dip));
            assert_eq!(effective_sidebar_width(scale(220), preferred_dip, scale), scale(110));
        }
    }

    #[test]
    fn command_popup_fits_narrow_and_short_content_in_both_modes() {
        let docked = Rect { left: 200, top: 4, right: 480, bottom: 320 };
        let cramped = Rect { left: 420, top: 4, right: 480, bottom: 80 };
        let tiny = Rect { right: 421, bottom: 5, ..cramped };
        for split_picker in [false, true] {
            for (card, width) in [(docked, 240), (cramped, 60), (tiny, 1), (Rect::default(), 0)] {
                let (frame, webview) = command_bar_rects(card, 520, split_picker, |dip| dip);
                assert_eq!(frame.width(), width);
                assert_eq!(frame.left, card.left + (card.width() - width) / 2);
                assert!(frame.right <= card.right);
                assert!(frame.top >= card.top && frame.bottom <= card.bottom);
                assert!(frame.height() >= 58.min(card.height()));
                assert_eq!(webview.width(), width);
                assert_eq!(webview.height(), frame.height(), "a full list must fit its visible frame");
            }
        }
    }

    #[test]
    fn command_popup_keeps_its_size_and_position_in_a_full_size_window() {
        let card = Rect { left: 420, top: 4, right: 1280, bottom: 824 };
        for split_picker in [false, true] {
            let (frame, webview) = command_bar_rects(card, 300, split_picker, |dip| dip);
            assert_eq!(frame, Rect { left: 510, top: 140, right: 1190, bottom: 440 });
            assert_eq!(webview, Rect { left: 0, top: 0, right: 680, bottom: 520 });
        }
    }

    #[test]
    fn sidebar_slide_reverses_from_its_current_position() {
        use super::Slide;

        let start = Instant::now();
        for (from, to) in [(0.0, 1.0), (1.0, 0.0)] {
            let mut slide = Slide::new(start, from, to);
            for elapsed in [Duration::ZERO, slide.duration / 4, slide.duration / 2] {
                let turn = start + elapsed;
                assert!(!slide.advance(turn));
                let mut reversed = Slide::new(turn, slide.current, from);
                assert_eq!(reversed.current, slide.current);
                assert!(reversed.advance(turn + reversed.duration));
                assert_eq!(reversed.current, from);
            }
        }
    }

    #[test]
    fn sidebar_metadata_requires_the_same_ids_order_and_sections() {
        let mut tabs = tabs(2, Duration::ZERO);
        let previous = [
            serde_json::json!({ "id": 1, "pinned": false, "group": null }),
            serde_json::json!({ "id": 2, "pinned": false, "group": null }),
        ];
        let ordered = |tabs: &[Tab]| sidebar_order_matches(&[&tabs[0], &tabs[1]], &previous);
        tabs[0].title = "New title".into();
        assert!(ordered(&tabs));
        assert!(!sidebar_order_matches(&[&tabs[1]], &previous));
        assert!(!sidebar_order_matches(&[&tabs[1], &tabs[0]], &previous));
        tabs[0].group = Some("Reading".into());
        assert!(!ordered(&tabs));
        tabs[0].group = None;
        tabs[0].pin = Some(tabs[0].page());
        assert!(!ordered(&tabs));
    }

    #[test]
    fn repeated_state_and_sound_changes_do_not_rewrite_page_metadata() {
        use super::PageState;
        let mut tab = tabs(1, Duration::ZERO).pop().unwrap();
        let state = || PageState { title: Some("Inbox".into()), can_back: Some(true), can_forward: Some(true), ..Default::default() };
        assert_eq!(tab.apply_state(state()), (true, true));
        assert_eq!(tab.apply_state(state()), (false, false));
        assert_eq!(tab.apply_state(PageState { audible: Some(true), muted: Some(true), ..state() }), (false, true));
        assert!(tab.audible && tab.muted && tab.can_back && tab.can_forward);
    }

    #[test]
    fn stop_before_controller_creation_invalidates_the_late_callback_and_can_retry() {
        let mut tab = tabs(1, Duration::ZERO).pop().unwrap();
        let first = TabViewId::new(tab.id);
        tab.begin_view(first, 0);
        tab.pending_url = Some("https://example.org/next".into());
        tab.stop_before_open();
        assert!(!tab.accepts_view(first) && !tab.loading && !tab.creating);
        assert_eq!(tab.view_error(), Some("Loading stopped"));
        assert_eq!(tab.retry_url.as_deref(), Some("https://example.org/next"));
        tab.prepare_retry();
        tab.begin_view(TabViewId::new(tab.id), 1);
        assert_eq!(tab.load_url(), "https://example.org/next");
        assert_eq!(tab.view_error(), None);
        assert!(!tab.accepts_view(first));
    }

    #[test]
    fn failed_tab_start_clears_creation_and_can_retry_the_pending_address() {
        let mut tab = tabs(1, Duration::ZERO).remove(0);
        let first = TabViewId::new(tab.id);
        tab.pending_url = Some("https://example.com/retry".into());
        tab.begin_view(first, 0);
        assert!(tab.creating && tab.loading && tab.accepts_view(first));

        tab.fail_view();
        assert!(!tab.creating && !tab.loading && !tab.accepts_view(first));
        assert_eq!(tab.view_error(), Some("Could not open page"));

        tab.prepare_retry();
        let retry = TabViewId::new(tab.id);
        tab.begin_view(retry, 1);
        assert!(tab.accepts_view(retry) && !tab.accepts_view(first));
        assert_eq!(tab.load_url(), "https://example.com/retry");
        assert_eq!(tab.view_error(), None);
    }

    #[test]
    fn callbacks_from_a_view_in_the_previous_profile_are_stale() {
        let mut tab = tabs(1, Duration::ZERO).remove(0);
        let first = TabViewId::new(tab.id);
        tab.begin_view(first, 0);

        tab.profile = Some(7);
        assert!(!tab.accepts_view(first));
        tab.reset_view();
        let second = TabViewId::new(tab.id);
        tab.begin_view(second, 0);
        assert!(tab.accepts_view(second));
        assert!(!tab.accepts_view(first));
    }

    #[test]
    fn controller_placeholder_cannot_replace_the_tab_address_during_startup() {
        let mut tab = tabs(1, Duration::ZERO).remove(0);
        tab.pending_url = None;
        tab.update_source("about:blank".into());
        tab.update_source(String::new());
        assert_eq!(tab.load_url(), "https://example.com/1");

        tab.navigating_to_blank = true;
        tab.update_source("about:blank".into());
        assert_eq!(tab.load_url(), "about:blank");
    }

    #[test]
    fn agent_tabs_skip_the_archive_and_freezing_while_their_task_works() {
        let hour = Duration::from_secs(3600);
        let mut all = tabs(4, 13 * hour);
        // 3 is an agent tab; 2 is a tab a task works in (a foreground task, the user's tab).
        all[2].owner = Some(7);
        let held = [2, 3];
        let now = super::now_secs();
        assert_eq!(idle_tabs(&all, now, 12 * 3600, &held), vec![1, 4], "agent tabs close on their own, never to the archive");
        assert_eq!(suspendable(&all, Instant::now(), Duration::from_secs(300), &held), vec![1, 4]);
        // Once the task is done, the user's tab is like any other; the agent tab still isn't archived.
        assert_eq!(idle_tabs(&all, now, 12 * 3600, &[]), vec![1, 2, 4]);
        assert_eq!(suspendable(&all, Instant::now(), Duration::from_secs(300), &[]), vec![1, 2, 3, 4]);
    }

    #[test]
    fn agent_tabs_close_a_while_after_their_task_ends() {
        let mut all = tabs(3, Duration::ZERO);
        let now = Instant::now();
        all[0].owner = Some(1);
        all[1].owner = Some(1);
        assert!(expired_agent_tabs(&all, now, &[]).is_empty(), "not while the task runs (no time set)");
        all[0].agent_until = Some(now + AGENT_TAB_LINGER);
        all[1].agent_until = Some(now - Duration::from_secs(1));
        assert_eq!(expired_agent_tabs(&all, now, &[]), vec![2]);
        assert!(expired_agent_tabs(&all, now, &[2]).is_empty(), "not while it's on screen, or a task works in it again");
        assert_eq!(expired_agent_tabs(&all, now + AGENT_TAB_LINGER, &[]), vec![1, 2]);
        // Kept: the user's now.
        all[1].owner = None;
        assert!(expired_agent_tabs(&all, now, &[]).is_empty());
    }

    #[test]
    fn agent_tabs_arent_saved_with_the_session() {
        let mut all = tabs(4, Duration::ZERO);
        all[1].owner = Some(3);
        let p = Profiles::default();
        let ids: Vec<TabId> = saved_tabs(&all, &p).iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 3, 4], "indices in session.json count only these");
        all[1].owner = None;
        assert_eq!(saved_tabs(&all, &p).len(), 4, "a kept tab is saved");
    }

    fn space(id: u32, active: Option<TabId>, profile: Option<u32>) -> Space {
        Space {
            appearance: serde_json::Value::Null, id, name: format!("S{id}"), color: "#5b6cf0".into(), tab_groups: Vec::new(),
            collapsed_tab_groups: Vec::new(), active, profile, arc_source: None,
        }
    }

    #[test]
    fn tabs_in_temporary_profiles_arent_saved() {
        let mut p = Profiles::default();
        let work = p.add("Work").unwrap();
        let temp = p.add_temporary(None);
        let mut all = tabs(4, Duration::ZERO);
        all[0].profile = Some(work);
        all[1].profile = Some(temp);
        all[2].owner = Some(1);
        let ids: Vec<TabId> = saved_tabs(&all, &p).iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 4]);
    }

    #[test]
    fn session_round_trip_with_tab_groups() {
        let mut tabs = tabs(3, Duration::ZERO);
        tabs[0].group = Some("Review".into());
        tabs[1].space = 2;
        tabs[1].group = Some("Review".into());
        tabs[2].group = Some("Removed group".into());
        let mut spaces = vec![space(1, Some(1), None), space(2, Some(2), None)];
        spaces[0].tab_groups = vec!["Review".into(), "Empty group".into()];
        spaces[0].collapsed_tab_groups = vec!["Review".into(), "Removed group".into()];
        let saved = session_value(&tabs, &spaces, None, 1, &Profiles::default());
        let restored = session::parse(&saved.to_string()).unwrap();
        assert_eq!(restored.spaces[0].tab_groups, ["Review", "Empty group"]);
        assert_eq!(restored.spaces[0].collapsed_tab_groups, ["Review"]);
        assert!(restored.spaces[1].tab_groups.is_empty());
        assert!(restored.spaces[1].collapsed_tab_groups.is_empty());
        assert_eq!(restored.tabs.iter().map(|t| t.group.as_deref()).collect::<Vec<_>>(), [Some("Review"), None, None]);
    }

    #[test]
    fn session_keeps_tab_colors_from_the_palette() {
        let mut all = tabs(3, Duration::ZERO);
        all[0].color = Some("#30a46c".into());
        all[1].color = Some("invalid".into());
        let saved = session_value(&all, &[space(1, Some(1), None)], None, 1, &Profiles::default());
        let restored = session::parse(&saved.to_string()).unwrap();
        assert_eq!(restored.tabs.iter().map(|t| t.color.as_deref()).collect::<Vec<_>>(), [Some(crate::actions::SPACE_COLORS[2]), None, None]);
    }

    #[test]
    fn session_round_trip_with_profiles() {
        let mut p = Profiles::default();
        let work = p.add("Work").unwrap();
        let japan = p.add("Japan").unwrap();
        let temp = p.add_temporary(Some(1));
        let mut all = tabs(5, Duration::ZERO);
        all[0].profile = Some(work);
        all[1].profile = Some(temp);
        all[3].space = 2;
        all[3].profile = Some(japan);
        all[4].space = 2;
        // Space 1 opens new tabs in Work and was showing the temporary tab; space 2 in main.
        let spaces = vec![space(1, Some(2), Some(work)), space(2, Some(4), None)];
        let v = session_value(&all, &spaces, Some(Split { left: 1, right: 3, ratio: 6500 }), 2, &p);
        let s = session::parse(&v.to_string()).unwrap();
        let got: Vec<(&str, Option<u32>, usize)> = s.tabs.iter().map(|t| (t.page.url.as_str(), t.profile, t.space)).collect();
        assert_eq!(
            got,
            vec![
                ("https://example.com/1", Some(work), 0),
                ("https://example.com/3", None, 0),
                ("https://example.com/4", Some(japan), 1),
                ("https://example.com/5", None, 1),
            ],
            "the temporary tab is left out"
        );
        assert_eq!(s.spaces.iter().map(|sp| (sp.active, sp.profile)).collect::<Vec<_>>(), vec![(None, Some(work)), (Some(2), None)]);
        assert_eq!(s.split, Some((0, 1)));
        assert_eq!(s.split_ratio, Some(6500));
        assert_eq!(s.space, 1);
        assert_eq!(s.profiles.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Work", "Japan"]);
        // And back: the same profiles, and new ids still never clash.
        let mut back = Profiles::from_saved(&s.profiles, s.next_profile);
        assert_eq!(back.get(work), p.get(work));
        assert!(back.add("Later").unwrap() > temp);
    }

    #[test]
    fn deleting_a_profile_closes_its_tabs_and_keeps_spaces_isolated() {
        let mut all = tabs(4, Duration::ZERO);
        all[1].profile = Some(7);
        all[2].profile = Some(8);
        all[3].profile = Some(7);
        all[3].space = 2;
        let mut spaces = vec![space(1, None, Some(7)), space(2, None, Some(8))];
        let mut profiles = Profiles::from_saved(&[], 8);
        assert_eq!(forget_profile(&all, &mut spaces, &mut profiles, 7), vec![2, 4], "in every space");
        assert_eq!(spaces.iter().map(|s| s.profile).collect::<Vec<_>>(), vec![Some(9), Some(8)]);
    }

    #[test]
    fn held_tabs_off_screen_are_parked_and_let_go_after() {
        let mut all = tabs(5, Duration::ZERO);
        // Tab 5's webview is still starting: nothing to park yet.
        let has_view = |t: &Tab| t.id != 5;
        // 1 is on screen; 2, 3 and 5 are held by tasks.
        assert_eq!(park_changes(&all, &[1, 2, 3, 5], &[1], has_view), (vec![2, 3], vec![]));
        all[1].parked = true;
        all[2].parked = true;
        // 2's task let go of it: hidden again. 3 still parked.
        assert_eq!(park_changes(&all, &[3], &[1], has_view), (vec![3], vec![2]));
        // The user looked at 3: shown normally, not parked.
        assert_eq!(park_changes(&all, &[3], &[3], has_view), (vec![], vec![2, 3]));
    }

    #[test]
    fn reads_page_background_colors() {
        // Script results arrive as JSON, so the string arrives quoted.
        assert_eq!(parse_rgb(r#""rgb(255, 255, 255)""#), Some((255, 255, 255)));
        assert_eq!(parse_rgb("rgb(18, 18, 18)"), Some((18, 18, 18)));
        assert_eq!(parse_rgb("rgba(13, 17, 23, 1)"), Some((13, 17, 23)));
        assert_eq!(parse_rgb("null"), None);
        assert_eq!(parse_rgb(r#""garbage(1, x)""#), None);
        assert_eq!(parse_rgb(""), None);
    }

    #[test]
    fn dialogs_center_in_the_whole_client_and_fit_at_any_scale() {
        for (width, height, scale) in [(1280, 800, 1), (911, 647, 2), (480, 320, 1)] {
            let client = Rect { left: 0, top: 0, right: width, bottom: height };
            for measured in [120, 520] {
                let (frame, bounds) = super::centered_popup_rects(client, 400, measured, 480, |dip| dip * scale);
                assert!((frame.left + frame.right - width).abs() <= 1);
                assert!((frame.top + frame.bottom - height).abs() <= 1);
                assert!(frame.left > 0 && frame.top > 0);
                assert_eq!(frame.width(), bounds.width());
                assert_eq!(frame.height(), (measured * scale).min(bounds.height()));
            }
        }
    }

    #[test]
    fn page_corner_starts_below_the_toolbar() {
        let card = Rect { left: 220, top: 4, right: 800, bottom: 600 };
        let corners = super::page_corners([card, Rect::default()], 30, 10);
        assert_eq!(corners[0], Rect { left: 220, top: 34, right: 230, bottom: 44 });
        assert_eq!(corners[1].right, card.right);
        assert_eq!(corners[2].bottom, card.bottom);
        assert_eq!((corners[3].right, corners[3].bottom), (card.right, card.bottom));
        assert_eq!(super::page_corners([card; 2], 0, 0), [Rect::default(); 4]);
        assert_eq!(super::page_corners([Rect { bottom: 40, ..card }; 2], 30, 10), [Rect::default(); 4]);
    }

    #[test]
    fn split_and_reversed_preview_keep_the_divider_square() {
        let full = Rect { left: 220, top: 4, right: 1010, bottom: 600 };
        let single = super::page_corners([full, Rect::default()], 40, 10);
        for seam in [420, 615, 806] {
            let left = Rect { right: seam, ..full };
            let right = Rect { left: seam + 4, ..full };
            assert_eq!(super::page_corners([left, right], 40, 10), single);
            assert_eq!(super::page_corners([right, left], 40, 10), single);
        }
    }

    #[test]
    fn agent_width_is_reserved_before_the_split() {
        for scale in [1, 2] {
            let px = |n| n * scale;
            let width = |available, split| super::agent_width(px(available), px(372), split, px);
            assert_eq!(width(1000, true), px(372));
            assert_eq!(width(740, true), px(336));
            assert_eq!(width(740, false), px(372));
            assert_eq!(width(580, false), px(304));
            assert_eq!(width(336, false), px(240));
            assert_eq!(width(0, false), 0);
        }
    }

    #[test]
    fn zoom_steps_from_current_level_and_respects_limits() {
        assert_eq!(super::step_page_zoom(1.0, true), 1.1);
        assert_eq!(super::step_page_zoom(1.10001, false), 1.0);
        assert_eq!(super::step_page_zoom(2.5, true), 3.0);
        assert_eq!(super::step_page_zoom(3.0, true), 3.0);
        assert_eq!(super::step_page_zoom(4.0, true), 4.0);
        assert_eq!(super::step_page_zoom(0.5, false), 0.5);
    }

    #[test]
    fn rect_size() {
        let r = Rect { left: 10, top: 20, right: 110, bottom: 70 };
        assert_eq!((r.width(), r.height()), (100, 50));
    }
}
