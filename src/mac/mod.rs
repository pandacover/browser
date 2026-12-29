//! macOS: an AppKit window (tao) around WebKit webviews (wry), with the menu bar from muda.
//!
//! The window keeps the native traffic lights over a transparent title bar, and its content
//! reaches under them, so the sidebar's top row is the title bar. Inside the window a flipped
//! root view holds the panes, like the child windows on Windows: the page card, the split's
//! second card, the sidebar, and the command bar on top. Each pane is a layer-backed view, and
//! each webview is a subview of its pane. A card holds its toolbar along the top and its tabs'
//! webviews below it, with overlays rounding the page corners.
//!
//! The UI pages talk to the host through `window.chrome.webview` like on Windows; a small
//! script (`HOST_SHIM`) maps it onto wry's IPC. They're served from `browser://ui/`.
//!
//! Webview callbacks queue a `browser::Event` and wake the event loop with a user event.
//! Keyboard shortcuts are menu items (⌘T, ⌘L, ⌘W…), which also gives pages copy and paste.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    ffi::c_void,
    path::{Path, PathBuf},
    ptr::{NonNull, null_mut},
    rc::Rc,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use block2::RcBlock;
use muda::{
    Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
    accelerator::{Accelerator, Code, Modifiers},
};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, ProtocolObject, Sel},
};
use objc2_app_kit::{
    NSAlert, NSAlertSecondButtonReturn, NSApplication, NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSCursor, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
    NSCompositingOperation, NSImage, NSPasteboard, NSPasteboardTypeString, NSResponder, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowButton,
    NSWindowDidDeminiaturizeNotification, NSWindowDidMiniaturizeNotification,
};
use objc2_core_graphics::CGColor;
use objc2_quartz_core::{CALayer, CATransaction};
use objc2_foundation::{
    NSData, NSDate, NSDictionary, NSError, NSHTTPURLResponse, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSNotification, NSNotificationCenter, NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSUUID,
    NSURL, NSURLErrorFailingURLErrorKey, NSURLRequest,
};
use objc2_web_kit::{
    WKDownload, WKFullscreenState, WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy,
    WKScriptMessage, WKScriptMessageHandler, WKUIDelegate, WKURLSchemeHandler, WKURLSchemeTask,
    WKUserContentController, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::{Event as LoopEvent, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::macos::{ActivationPolicy, EventLoopExtMacOS, WindowBuilderExtMacOS, WindowExtMacOS},
    window::{Theme, Window, WindowBuilder},
};
use wry::{
    NewWindowResponse, WebView, WebViewBuilder, WebViewBuilderExtDarwin, WebViewBuilderExtMacos, WebViewExtDarwin,
    WebViewExtMacOS, WryWebView,
    http::{Request, Response},
    raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle},
};

use crate::{
    browser::{
        self, ChromeLayout, Command, ENTRY_MESSAGE, Event, MAX_ENTRY_MESSAGE, PageState, ProfileId, Rect, SPLIT_DIVIDER_HIT_DIP,
        SplitResize, Store, Support, Surface, TabId, TabViewId, TimerId, USER_INPUT_MESSAGE, VoiceInput, WindowAction, split_hit_rect,
    },
    theme::{Palette, Rgb},
    voice,
};

mod destinations;
mod files;
mod login;
mod navigation;
mod notify;
mod resources;

pub use files::downloads_dir;
pub use login::set_start_at_login;

type Res<T> = Result<T, String>;

/// The UI is served from this scheme (`browser://ui/…`), straight from the `ui/` folder.
const SCHEME: &str = "browser";
pub const UI_ORIGIN: &str = "browser://ui/";
pub const UI_URL: &str = "browser://ui/chrome.html";
pub const COMMAND_URL: &str = "browser://ui/command.html";
pub const SIDEBAR_TOGGLE_URL: &str = "browser://ui/sidebar-toggle.html";
pub const TOOLBAR_URL: &str = "browser://ui/toolbar.html";
pub const NEW_TAB_URL: &str = "browser://ui/newtab.html";
pub const SETTINGS_URL: &str = "browser://ui/settings.html";
pub const LIBRARY_URL: &str = "browser://ui/library.html";
pub const BRAND_ICON_URL: &str = "browser://ui/brand-icon.png";
pub const AGENT_URL: &str = "browser://ui/agent.html";
/// macOS resizes the window from its edges itself, over the webviews.
pub const TOP_RESIZE_DIP: i32 = 0;
pub const LIVE_SPLIT_RESIZE: bool = true;
/// WKWebView has no way to mute a page, so agent tabs play sound (the Agent group says so).
pub const CAN_MUTE: bool = false;
/// Not used here either, for the same reason: the outgoing tab can't be held until the
/// incoming one says it has drawn, because tab pages can't say so.
pub const HOLD_OUTGOING_TABS: bool = false;
/// WebKit has no favicon API, so after each load the page is asked for its icon link.
pub const FAVICON_SCRIPT: Option<&str> = Some(
    r#"(() => {
  const link = [...document.querySelectorAll("link[rel~='icon' i], link[rel='apple-touch-icon' i]")].find((l) => l.href);
  if (link) return link.href;
  return /^https?:$/.test(location.protocol) ? location.origin + "/favicon.ico" : "";
})()"#,
);

/// WebKit needs no shared environment; webviews can be made right away.
pub type Env = ();

const MIN_WIDTH: f64 = 480.0;
const MIN_HEIGHT: f64 = 320.0;
/// Window controls centered in the 40-point toolbar row.
const TRAFFIC_LIGHTS: (f64, f64) = (14.0, 20.0);
const COMMAND_RADIUS: f64 = 12.0;
/// The sidebar slide moves at most this often.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

/// Gives the UI pages the same `chrome.webview` WebView2 does: `postMessage(string)` to the
/// host, and `message` events whose `data` is what the host sent (`View::post_json`).
/// Tested in tests/ui.mjs.
const HOST_SHIM: &str = include_str!("../../ui/mac-host.js");
/// The command bar closes when it loses focus (a click elsewhere, switching apps), like the
/// popup window on Windows.
const COMMAND_BLUR: &str = r#"window.addEventListener("blur", () => window.ipc.postMessage("__deactivated"));"#;
const DEACTIVATED: &str = "__deactivated";

enum UserEvent {
    /// Drain the browser's event queue.
    Wake,
    Menu(muda::MenuId),
}

/// A repeating timer, like `SetTimer` on Windows.
struct Timer {
    id: TimerId,
    every: Duration,
    next: Instant,
}

/// For waking the loop from the agent's worker threads (`wake_any_thread`).
static ANY_THREAD_PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();

thread_local! {
    /// The hold-to-talk key (⌃Space) is down.
    static TALK_KEY: Cell<bool> = const { Cell::new(false) };
    static PROXY: RefCell<Option<EventLoopProxy<UserEvent>>> = const { RefCell::new(None) };
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
    static TIMERS: RefCell<Vec<Timer>> = const { RefCell::new(Vec::new()) };
    /// When the sidebar slide's next frame is due.
    static ANIMATE_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static QUIT: Cell<bool> = const { Cell::new(false) };
    /// Tab webviews (by address) and their tabs, to tell which tab a click lands in.
    static TAB_VIEWS: RefCell<Vec<(usize, TabViewId)>> = const { RefCell::new(Vec::new()) };
}

pub fn run(urls: Vec<String>, hidden: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    event_loop.set_activation_policy(ActivationPolicy::Regular);
    let proxy = event_loop.create_proxy();
    PROXY.with(|p| *p.borrow_mut() = Some(proxy.clone()));
    let _ = ANY_THREAD_PROXY.set(Mutex::new(proxy.clone()));

    let menu = build_menu()?;
    menu.init_for_nsapp();
    let menu_proxy = Mutex::new(proxy);
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Ok(p) = menu_proxy.lock() {
            let _ = p.send_event(UserEvent::Menu(e.id));
        }
    }));

    let window = WindowBuilder::new()
        .with_title("New Tab")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT))
        .with_visible(false)
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
        .with_traffic_light_inset(LogicalPosition::new(TRAFFIC_LIGHTS.0, TRAFFIC_LIGHTS.1))
        .with_automatic_window_tabbing(false)
        .build(&event_loop)?;
    let window = Rc::new(window);
    WINDOW.with(|w| *w.borrow_mut() = Some(window.clone()));

    let palette = Palette::new(window.theme() == Theme::Dark);
    let (r, g, b) = palette.strip;
    // Paint empty areas in the UI's own color so there is no white flash on start.
    window.set_background_color(Some((r, g, b, 255)));
    let host = Host::new(window.clone(), palette)?;
    install_click_monitor();

    // Puts the window back where it was last time (if the session is restored).
    let maximized = browser::start(host, urls, palette)?;
    if maximized {
        window.set_maximized(true);
    }
    if !hidden {
        window.set_visible(true);
        window.set_focus();
    }

    event_loop.run(move |event, _, control_flow| {
        // The menu bar lives as long as the loop.
        let _ = &menu;
        match event {
            LoopEvent::UserEvent(UserEvent::Wake) => {
                WAKE_PENDING.set(false);
                browser::drain_events();
            }
            LoopEvent::UserEvent(UserEvent::Menu(id)) if id.as_ref() == "quitBrowser" => request_quit(),
            LoopEvent::UserEvent(UserEvent::Menu(id)) => {
                if let Some(cmd) = menu_command(id.as_ref()) {
                    browser::post(Event::Command(cmd));
                }
            }
            LoopEvent::WindowEvent { event, .. } => match event {
                WindowEvent::Resized(_) => browser::with_browser_or_defer(|b| b.on_resize()),
                WindowEvent::Moved(_) => {
                    browser::with_browser(|b| b.on_move());
                }
                WindowEvent::Focused(true) => {
                    browser::with_browser(|b| b.on_window_focus());
                }
                // The hold-to-talk key's release would go to whatever has focus now.
                WindowEvent::Focused(false) => {
                    TALK_KEY.set(false);
                    browser::post(Event::CommandBarDeactivated);
                    browser::post(Event::Voice(VoiceInput::Blur));
                    browser::post(Event::SplitResize(SplitResize::Cancel));
                }
                WindowEvent::CloseRequested => request_quit(),
                _ => {}
            },
            // The Dock icon was clicked while the window was hidden (started for routines).
            LoopEvent::Reopen { has_visible_windows: false, .. } => {
                WINDOW.with(|w| {
                    if let Some(w) = w.borrow().as_ref() {
                        w.set_visible(true);
                        w.set_focus();
                    }
                });
            }
            LoopEvent::Opened { urls } => {
                browser::post(Event::LaunchUrls(urls.into_iter().map(|url| url.to_string()).collect()));
            }
            LoopEvent::LoopDestroyed => browser::shutdown(),
            _ => {}
        }
        run_due_timers();
        if QUIT.replace(false) && confirm_quit() {
            browser::shutdown();
            *control_flow = ControlFlow::Exit;
            return;
        }
        *control_flow = match next_deadline() {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        };
    });
}

/// Wake the event loop to drain the event queue.
pub fn wake() {
    if WAKE_PENDING.replace(true) {
        return;
    }
    PROXY.with(|p| {
        if let Some(p) = &*p.borrow() {
            let _ = p.send_event(UserEvent::Wake);
        }
    });
}

/// Wake the event loop from another thread (`browser::post_from_worker`). Always sends: the
/// main thread's `WAKE_PENDING` can't be read from here.
pub fn wake_any_thread() {
    if let Some(Ok(p)) = ANY_THREAD_PROXY.get().map(|p| p.lock()) {
        let _ = p.send_event(UserEvent::Wake);
    }
}

pub fn allow_launch_foreground(_: u32) {}

fn confirm_quit() -> bool {
    match browser::prepare_quit() {
        Ok(()) => true,
        Err(error) => {
            let alert = NSAlert::new(MainThreadMarker::new().expect("AppKit main thread"));
            alert.setMessageText(&NSString::from_str("Browser storage"));
            alert.setInformativeText(&NSString::from_str(&error));
            alert.addButtonWithTitle(&NSString::from_str("Keep Browser open"));
            alert.addButtonWithTitle(&NSString::from_str("Close Browser anyway"));
            alert.runModal() == NSAlertSecondButtonReturn
        }
    }
}

fn request_quit() {
    QUIT.set(true);
    wake();
}

pub fn run_window_actions(actions: Vec<WindowAction>) {
    let Some(window) = WINDOW.with(|w| w.borrow().clone()) else { return };
    for action in actions {
        match action {
            WindowAction::Minimize => window.set_minimized(true),
            WindowAction::Maximize => window.set_maximized(true),
            WindowAction::Restore => window.set_maximized(false),
            WindowAction::Close => request_quit(),
            WindowAction::Drag => drag_window(&ns_window_of(&window)),
            WindowAction::PickFolder => files::pick_folder(),
            WindowAction::PickArc(kind) => files::pick_arc(kind),
            WindowAction::OpenFile(path) => files::open(&path),
            WindowAction::RevealFile(path) => files::reveal(&path),
        }
    }
}

/// Move the window with the mouse, from a press the sidebar's top row reported. That
/// press has been handled by the time the message arrives, so the drag starts from a
/// fresh one at the cursor (only while the button is still down).
fn drag_window(window: &NSWindow) {
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        return;
    }
    let location = window.mouseLocationOutsideOfEventStream();
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDown,
        location,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    );
    if let Some(event) = event {
        window.performWindowDragWithEvent(&event);
    }
}

pub fn fatal(msg: &str) {
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Browser"));
        alert.setInformativeText(&NSString::from_str(msg));
        alert.runModal();
    }
    std::process::exit(1);
}

/// WebKit needs nothing started first.
pub fn start_environment(generation: u64) -> Res<()> {
    browser::post(Event::EnvironmentReady(generation, Ok(())));
    Ok(())
}

// ------------------------------------------------------------------ timers

fn run_due_timers() {
    let now = Instant::now();
    let due: Vec<TimerId> = TIMERS.with(|t| {
        let mut timers = t.borrow_mut();
        timers
            .iter_mut()
            .filter(|timer| timer.next <= now)
            .map(|timer| {
                timer.next = now + timer.every;
                timer.id
            })
            .collect()
    });
    for id in due {
        // An earlier timer may have killed this one.
        if TIMERS.with(|t| t.borrow().iter().any(|timer| timer.id == id)) {
            browser::with_browser(|b| b.on_timer(id));
        }
    }
    if ANIMATE_AT.get().is_some_and(|at| at <= now) {
        ANIMATE_AT.set(None);
        browser::with_browser(|b| b.animate());
    }
}

fn next_deadline() -> Option<Instant> {
    let timers = TIMERS.with(|t| t.borrow().iter().map(|timer| timer.next).min());
    match (timers, ANIMATE_AT.get()) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

// ------------------------------------------------------------------ menu bar

pub fn copy_text(text: &str) -> Res<()> {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
        .then_some(()).ok_or_else(|| "Could not write to the pasteboard".into())
}

fn build_menu() -> muda::Result<Menu> {
    let cmd = Modifiers::META;
    let item = |id: &str, text: &str, mods: Modifiers, key: Code| {
        MenuItem::with_id(id, text, true, Some(Accelerator::new(mods, key)))
    };
    let sep = PredefinedMenuItem::separator;

    let app = Submenu::with_items(
        "Browser",
        true,
        &[
            &PredefinedMenuItem::about(None, None),
            &item("browserSettings", "Settings…", cmd, Code::Comma),
            &sep(),
            &PredefinedMenuItem::services(None),
            &sep(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &sep(),
            &item("quitBrowser", "Quit Browser", cmd, Code::KeyQ),
        ],
    )?;
    let file = Submenu::with_items(
        "File",
        true,
        &[
            &item("newTab", "New Tab", cmd, Code::KeyT),
            &item("reopenTab", "Reopen Closed Tab", cmd | Modifiers::SHIFT, Code::KeyT),
            &item("editAddress", "Open Location…", cmd, Code::KeyL),
            &item("searchTabs", "Search Tabs…", cmd, Code::KeyK),
            &sep(),
            &item("closeTab", "Close Tab", cmd, Code::KeyW),
        ],
    )?;
    // Without these, ⌘C/⌘V/⌘A/⌘Z do nothing in web pages on macOS.
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &sep(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &item("copyTabUrl", "Copy Tab URL", cmd | Modifiers::SHIFT, Code::KeyC),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )?;
    let view = Submenu::with_items(
        "View",
        true,
        &[
            &item("toggleSidebar", "Show or Hide Sidebar", cmd, Code::KeyS),
            &item("toggleSplit", "Split View", cmd, Code::Backslash),
            &item("toggleAgent", "Show or Hide Agent", cmd, Code::KeyJ),
            &item("askSelection", "Ask the Agent About the Selection", cmd | Modifiers::SHIFT, Code::KeyJ),
            &sep(),
            &item("reload", "Reload Page", cmd, Code::KeyR),
            &item("zoomIn", "Zoom In", cmd, Code::Equal),
            &item("zoomOut", "Zoom Out", cmd, Code::Minus),
            &item("resetZoom", "Actual Size", cmd, Code::Digit0),
            &sep(),
            &item("toggleFullscreen", "Full Screen", cmd | Modifiers::CONTROL, Code::KeyF),
        ],
    )?;
    let history = Submenu::with_items(
        "History",
        true,
        &[&item("back", "Back", cmd, Code::BracketLeft), &item("forward", "Forward", cmd, Code::BracketRight)],
    )?;
    let bookmarks =
        Submenu::with_items("Bookmarks", true, &[&item("toggleBookmark", "Bookmark This Page", cmd, Code::KeyD)])?;

    let tabs = Submenu::with_items(
        "Tabs",
        true,
        &[
            &item("nextTab", "Next Tab", cmd | Modifiers::ALT, Code::ArrowRight),
            &item("prevTab", "Previous Tab", cmd | Modifiers::ALT, Code::ArrowLeft),
            &sep(),
        ],
    )?;
    const DIGITS: [Code; 9] = [
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];
    for (i, &digit) in DIGITS.iter().enumerate().take(8) {
        tabs.append(&item(&format!("tab:{i}"), &format!("Tab {}", i + 1), cmd, digit))?;
    }
    tabs.append(&item("tab:last", "Last Tab", cmd, Code::Digit9))?;
    tabs.append(&sep())?;
    for (i, &digit) in DIGITS.iter().enumerate() {
        tabs.append(&item(&format!("space:{i}"), &format!("Space {}", i + 1), Modifiers::CONTROL, digit))?;
    }

    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &sep(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ],
    )?;
    window.set_as_windows_menu_for_nsapp();

    Menu::with_items(&[&app, &file, &edit, &view, &history, &bookmarks, &tabs, &window])
}

/// The browser command for a menu item's id.
fn menu_command(id: &str) -> Option<Command> {
    use Command::*;
    Some(match id {
        "newTab" | "searchTabs" => NewTab,
        "reopenTab" => ReopenClosedTab,
        "editAddress" => EditAddress,
        "copyTabUrl" => CopyTabUrl,
        "closeTab" => CloseTab,
        "toggleSidebar" => ToggleSidebar,
        "browserSettings" => Settings,
        "toggleSplit" => ToggleSplit,
        "toggleAgent" => ToggleAgent,
        "askSelection" => AskSelection,
        "reload" => Reload,
        "zoomIn" => ZoomIn,
        "zoomOut" => ZoomOut,
        "resetZoom" => ResetZoom,
        "toggleFullscreen" => ToggleFullscreen,
        "back" => Back,
        "forward" => Forward,
        "toggleBookmark" => ToggleBookmark,
        "nextTab" => NextTab,
        "prevTab" => PrevTab,
        "tab:last" => SelectTab(usize::MAX),
        _ => {
            if let Some(n) = id.strip_prefix("tab:") {
                SelectTab(n.parse().ok()?)
            } else {
                SelectSpace(id.strip_prefix("space:")?.parse().ok()?)
            }
        }
    })
}

// ------------------------------------------------------------------ views

define_class!(
    /// The window's content: everything else sits in it. Flipped, so frames are measured
    /// from the top left like on Windows; dragging its bare margins moves the window.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Vec<(NSRect, Retained<NSImage>)>>]
    #[name = "BrowserRootView"]
    struct RootView;

    impl RootView {
        // Minimizing to the Dock and restoring don't change the window's
        // dimensions, so tao need not send a resize for either transition.
        #[unsafe(method(browserMiniaturizationChanged:))]
        fn miniaturization_changed(&self, _notification: &NSNotification) {
            browser::post(Event::Resize);
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _rect: NSRect) {
            for (rect, image) in self.ivars().borrow().iter() {
                draw_frame_image(image, *rect);
            }
        }

        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            true
        }

        /// From its tracking area, wherever the cursor is in the window (over webviews too):
        /// touching the left edge slides a hidden sidebar out.
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            browser::with_browser(|b| b.on_mouse_move(p.x as i32));
        }
    }
);

define_class!(
    /// Holds webviews: the page cards (a toolbar and tabs), the sidebar, the command bar.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrowserPaneView"]
    struct PaneView;

    impl PaneView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrowserDialogBackdrop"]
    struct DialogBackdrop;

    impl DialogBackdrop {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            browser::post(Event::UiMessage(Surface::CommandBar, r#"{"cmd":"close"}"#.into()));
        }
    }
);

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrowserSplitDivider"]
    #[ivars = Retained<CALayer>]
    struct SplitDivider;

    impl SplitDivider {
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            // The replacement cursor API is only available starting with macOS 15.
            #[allow(deprecated)]
            self.addCursorRect_cursor(self.bounds(), &NSCursor::resizeLeftRightCursor());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let action = if event.clickCount() == 2 { SplitResize::Reset } else { SplitResize::Start(self.pointer_x(event)) };
            browser::post(Event::SplitResize(action));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            browser::post(Event::SplitResize(SplitResize::Drag(self.pointer_x(event))));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            browser::post(Event::SplitResize(SplitResize::Finish(self.pointer_x(event))));
        }
    }
);

fn frame_image(rect: Rect, rgba: Vec<u8>) -> Option<Retained<NSImage>> {
    use objc2_core_graphics::{CGBitmapInfo, CGImageAlphaInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage};
    let (w, h) = (rect.width() as usize, rect.height() as usize);
    if rgba.is_empty() || rgba.len() != w * h * 4 { return None }
    let data = NSData::from_vec(rgba);
    let provider = CGDataProvider::with_cf_data(Some((*data).as_ref()))?;
    let color = CGColorSpace::new_device_rgb()?;
    let image = unsafe { CGImage::new(w, h, 8, 32, w * 4, Some(&color),
        CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0), Some(&provider),
        std::ptr::null(), true, CGColorRenderingIntent::RenderingIntentDefault) }?;
    Some(NSImage::initWithCGImage_size(NSImage::alloc(), &image, ns_rect(rect).size))
}

fn draw_frame_image(image: &NSImage, rect: NSRect) {
    unsafe {
        image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
            rect, NSRect::ZERO, NSCompositingOperation::SourceOver, 1., true, None);
    }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = (Cell<Rgb>, usize, RefCell<Vec<u8>>)]
    #[name = "BrowserPageCorner"]
    struct PageCorner;

    impl PageCorner {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> { None }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _rect: NSRect) {
            let radius = self.bounds().size.width;
            let control = radius * (1.0 - 0.552_284_75);
            let path = NSBezierPath::bezierPath();
            let (color, index, pixels) = self.ivars();
            let point = |x, y| NSPoint::new(if index & 1 == 0 { x } else { radius - x }, if index & 2 == 0 { y } else { radius - y });
            path.moveToPoint(point(0.0, 0.0));
            path.lineToPoint(point(radius, 0.0));
            path.curveToPoint_controlPoint1_controlPoint2(point(0.0, radius), point(control, 0.0), point(0.0, control));
            path.closePath();
            let side = radius as i32;
            let rect = Rect { right: side, bottom: side, ..Rect::default() };
            if let Some(image) = frame_image(rect, pixels.borrow().clone()) {
                path.addClip();
                draw_frame_image(&image, self.bounds());
                return;
            }
            let (r, g, b) = color.get();
            NSColor::colorWithSRGBRed_green_blue_alpha(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0).setFill();
            path.fill();
        }
    }
);

impl PageCorner {
    fn new(mtm: MainThreadMarker, parent: &NSView, color: Rgb, index: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars((Cell::new(color), index, RefCell::new(Vec::new())));
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        parent.addSubview(&this);
        this.setWantsLayer(true);
        this.setHidden(true);
        this
    }

    fn place(&self, rect: Rect, color: Rgb, pixels: Vec<u8>) {
        let shown = rect.width() > 0;
        if shown {
            let changed = self.frame().size.width != rect.width() as f64;
            self.setFrame(ns_rect(rect));
            if self.ivars().0.replace(color) != color || changed || *self.ivars().2.borrow() != pixels {
                self.ivars().2.replace(pixels);
                self.setNeedsDisplay(true);
            }
        }
        self.setHidden(!shown);
    }
}

impl SplitDivider {
    fn new(mtm: MainThreadMarker, parent: &NSView, (r, g, b): Rgb) -> Retained<Self> {
        let line = CALayer::new();
        let color = CGColor::new_srgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0);
        line.setBackgroundColor(Some(&color));
        let this = Self::alloc(mtm).set_ivars(line);
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        parent.addSubview(&this);
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.addSublayer(this.ivars());
        }
        this.setHidden(true);
        this
    }

    fn place(&self, line: Rect) {
        let hit = split_hit_rect(line, SPLIT_DIVIDER_HIT_DIP);
        self.setFrame(ns_rect(hit));
        let x = line.left - hit.left;
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.ivars().setFrame(ns_rect(Rect { left: x, top: 0, right: x + line.width(), bottom: line.height() }));
        CATransaction::commit();
    }

    fn pointer_x(&self, event: &NSEvent) -> i32 {
        let local = self.convertPoint_fromView(event.locationInWindow(), None);
        (self.frame().origin.x + local.x).round() as i32
    }
}

impl RootView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(Vec::new()));
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // AppKit sends mouse moves to the webview under the cursor; a tracking area also
        // reports them here.
        let options =
            NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(&this), None)
        };
        this.addTrackingArea(&area);
        this
    }
}

impl PaneView {
    /// A layer-backed pane in `parent` (which is already in the window, so the layer exists).
    /// `clip`: its webview is clipped to the pane's rounded corners.
    fn new(mtm: MainThreadMarker, parent: &NSView, clip: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        parent.addSubview(&this);
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.setMasksToBounds(clip);
        }
        this
    }

    fn set_color(&self, (r, g, b): Rgb) {
        if let Some(layer) = self.layer() {
            let color = CGColor::new_srgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0);
            layer.setBackgroundColor(Some(&color));
        }
    }

    /// Round the corners, clipping what's inside to them.
    fn set_radius(&self, radius: f64) {
        if let Some(layer) = self.layer() {
            layer.setCornerRadius(radius);
            layer.setMasksToBounds(true);
        }
    }
}

fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.left as f64, r.top as f64), NSSize::new(r.width().max(0) as f64, r.height().max(0) as f64))
}

fn wry_rect(r: Rect) -> wry::Rect {
    wry::Rect {
        position: LogicalPosition::new(r.left as f64, r.top as f64).into(),
        size: LogicalSize::new(r.width().max(0) as f64, r.height().max(0) as f64).into(),
    }
}

/// WKWebView's desktop default lacks the Safari version and product tokens. Some sites,
/// including Google Images, use those tokens to select the full desktop experience.
fn safari_user_agent() -> Option<&'static str> {
    static USER_AGENT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    USER_AGENT.get_or_init(|| {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::NSBundle;

        let url = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str("com.apple.Safari"))?;
        let safari = NSBundle::bundleWithURL(&url)?;
        let version = safari.objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))?;
        let version = version.downcast::<NSString>().ok()?.to_string();
        Some(format!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{version} Safari/605.1.15"
        ))
    }).as_deref()
}

fn ns_window_of(window: &Window) -> Retained<NSWindow> {
    unsafe { Retained::retain(window.ns_window() as *mut NSWindow) }.expect("a tao window has an NSWindow")
}

/// Lets wry put a webview inside one of our panes (it adds webviews to the view it's given).
struct Parent(NonNull<c_void>);

impl Parent {
    fn of(view: &NSView) -> Parent {
        Parent(NonNull::from(view).cast())
    }
}

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(self.0));
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

/// In split view a click into the other side makes that side the active tab (WebView2's
/// `GotFocus` on Windows). AppKit has no such event for webviews, so every click is looked at.
fn install_click_monitor() {
    let block = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        if let Some(key) = tab_under(unsafe { event.as_ref() }) {
            key.post(Event::TabFocused(key.tab));
        }
        event.as_ptr()
    });
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &block) };
    // Watches for as long as the app runs.
    std::mem::forget(monitor);

    // Esc stops the agent while it works, wherever focus is (like the accelerator on
    // Windows). A menu item can't do it: it would take Esc from pages all the time.
    // Hold-to-talk (⌃Space) needs the key going up as well, which menus don't see either.
    let keys = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        // Caps Lock and Fn don't count.
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        let mods = e.modifierFlags() & held;
        let plain = mods.is_empty();
        let ty = e.r#type();
        if ty == NSEventType::FlagsChanged {
            if TALK_KEY.get() && !mods.contains(NSEventModifierFlags::Control) {
                TALK_KEY.set(false);
                browser::post(Event::Voice(VoiceInput::Key(false)));
            }
            return event.as_ptr();
        }
        if ty == NSEventType::KeyUp {
            if e.keyCode() == SPACE_KEY_CODE && TALK_KEY.get() {
                TALK_KEY.set(false);
                browser::post(Event::Voice(VoiceInput::Key(false)));
                return null_mut();
            }
            return event.as_ptr();
        }
        if e.keyCode() == SPACE_KEY_CODE && mods == NSEventModifierFlags::Control {
            if !e.isARepeat() {
                TALK_KEY.set(true);
                browser::post(Event::Voice(VoiceInput::Key(true)));
            }
            return null_mut();
        }
        if e.keyCode() == ESCAPE_KEY_CODE && plain && voice::claims_escape() {
            browser::post(Event::Voice(VoiceInput::Escape));
            return null_mut();
        }
        if voice::speaking() {
            // Any key stops the reading, and still does what it does.
            voice::set_speaking(false);
            browser::post(Event::Voice(VoiceInput::StopSpeaking));
        }
        // Accept the plus character as well as the menu's unshifted Command–Equals.
        if mods.difference(NSEventModifierFlags::Shift) == NSEventModifierFlags::Command
            && e.charactersIgnoringModifiers().is_some_and(|key| key.to_string() == "+")
        {
            browser::post(Event::Command(Command::ZoomIn));
            return null_mut();
        }
        if e.keyCode() == ESCAPE_KEY_CODE && plain && browser::agent_busy() {
            browser::post(Event::Command(Command::StopAgent));
            return null_mut();
        }
        event.as_ptr()
    });
    let mask = NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &keys) };
    std::mem::forget(monitor);
}

const ESCAPE_KEY_CODE: u16 = 53;
const SPACE_KEY_CODE: u16 = 49;

fn tab_under(event: &NSEvent) -> Option<TabViewId> {
    let mtm = MainThreadMarker::new()?;
    let window = event.window(mtm)?;
    let hit = window.contentView()?.hitTest(event.locationInWindow())?;
    let mut view = Some(hit);
    while let Some(v) = view {
        let address = Retained::as_ptr(&v) as usize;
        if let Some(key) = tab_view_at(address) {
            return Some(key);
        }
        view = unsafe { v.superview() };
    }
    None
}

// ------------------------------------------------------------------ the window

/// The main window and its panes.
pub struct Host {
    window: Rc<Window>,
    ns_window: Retained<NSWindow>,
    root: Retained<RootView>,
    /// The page cards; the second is the right side of a split.
    panes: [Retained<PaneView>; 2],
    page_corners: [Retained<PageCorner>; 4],
    agent: Retained<PaneView>,
    split_divider: Retained<SplitDivider>,
    sidebar: Retained<PaneView>,
    sidebar_color: Cell<Rgb>,
    sidebar_toggle: Retained<PaneView>,
    /// Draws the command bar's shadow, around `command`, which clips it to rounded corners.
    command_frame: Retained<PaneView>,
    dialog_backdrop: Retained<DialogBackdrop>,
    command: Retained<PaneView>,
    /// The agent's dock, over the page while it works with the panel closed.
    dock: Retained<PaneView>,
    /// The window's place before full screen.
    normal_placement: Cell<Option<(Rect, bool)>>,
    traffic_lights_shown: Cell<bool>,
}

impl Host {
    fn new(window: Rc<Window>, palette: Palette) -> Res<Host> {
        let mtm = MainThreadMarker::new().ok_or("the browser must run on the main thread")?;
        let ns_window = ns_window_of(&window);
        let content = ns_window.contentView().ok_or("the window has no content view")?;
        let root = RootView::new(mtm, content.bounds());
        root.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        content.addSubview(&root);
        root.setWantsLayer(true);
        unsafe {
            let center = NSNotificationCenter::defaultCenter();
            for name in [NSWindowDidMiniaturizeNotification, NSWindowDidDeminiaturizeNotification] {
                center.addObserver_selector_name_object(
                    &root, objc2::sel!(browserMiniaturizationChanged:), Some(name), Some(&ns_window),
                );
            }
        }

        // Added bottom to top: the sidebar stacks above the page so it can slide over it.
        let panes = [PaneView::new(mtm, &root, true), PaneView::new(mtm, &root, true)];
        panes[1].setHidden(true);
        let page_corners = std::array::from_fn(|i| PageCorner::new(mtm, &root, palette.strip, i));
        let agent = PaneView::new(mtm, &root, true);
        agent.set_color(palette.strip);
        let split_divider = SplitDivider::new(mtm, &root, palette.split_divider);
        let sidebar = PaneView::new(mtm, &root, true);
        let sidebar_toggle = PaneView::new(mtm, &root, true);
        let dock = PaneView::new(mtm, &root, true);
        dock.set_radius(COMMAND_RADIUS);
        dock.set_color(palette.panel);
        let backdrop = DialogBackdrop::alloc(mtm).set_ivars(());
        let dialog_backdrop: Retained<DialogBackdrop> = unsafe { msg_send![super(backdrop), initWithFrame: NSRect::ZERO] };
        root.addSubview(&dialog_backdrop);
        dialog_backdrop.setHidden(true);
        dialog_backdrop.setWantsLayer(true);
        if let Some(layer) = dialog_backdrop.layer() {
            layer.setBackgroundColor(Some(&CGColor::new_srgb(0.0, 0.0, 0.0, 0.24)));
        }
        let command_frame = PaneView::new(mtm, &root, false);
        if let Some(layer) = command_frame.layer() {
            layer.setShadowOpacity(if palette.dark { 0.5 } else { 0.22 });
            layer.setShadowRadius(18.0);
            layer.setShadowOffset(NSSize::new(0.0, -6.0));
        }
        let command = PaneView::new(mtm, &command_frame, true);
        command.set_radius(COMMAND_RADIUS);
        command.set_color(palette.panel);
        sidebar.set_color(palette.strip);

        let host = Host {
            window,
            ns_window,
            root,
            panes,
            page_corners,
            agent,
            split_divider,
            sidebar,
            sidebar_color: Cell::new(palette.strip),
            sidebar_toggle,
            command_frame,
            dialog_backdrop,
            command,
            dock,
            normal_placement: Cell::new(None),
            traffic_lights_shown: Cell::new(true),
        };
        host.place_command_bar(Rect { left: 0, top: 0, right: 680, bottom: 58 }, false, false);
        host.place_dock(Rect { left: 0, top: 0, right: 380, bottom: 52 }, false);
        Ok(host)
    }

    pub fn set_env(&mut self, _env: Env) {}

    /// Profiles (16): a persistent `WKWebsiteDataStore` per saved profile
    /// (`dataStoreForIdentifier:`, macOS 14+; wry silently falls back to the default store on
    /// older systems, so profiles are off there). A temporary profile has a non-persistent
    /// store per independently opened tab, which its native popups inherit.
    pub fn profile_support(&self) -> Support {
        let on = NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 14;
        Support { profiles: on, shared_temporary: false }
    }

    /// "Sign out of everything": remove all of a saved profile's website data;
    /// `Event::ProfileCleared(id)` follows. `then` runs after (deleting the store).
    fn clear_store(&self, store: &Store, then: impl Fn() + 'static) {
        let (Store::Saved { id: uuid, .. }, true, Some(mtm)) = (store, self.profile_support().profiles, MainThreadMarker::new()) else {
            return;
        };
        unsafe {
            let data = WKWebsiteDataStore::dataStoreForIdentifier(&NSUUID::from_bytes(*uuid), mtm);
            let types = WKWebsiteDataStore::allWebsiteDataTypes(mtm);
            let since = NSDate::dateWithTimeIntervalSince1970(0.0);
            data.removeDataOfTypes_modifiedSince_completionHandler(&types, &since, &RcBlock::new(then));
        }
    }

    pub fn clear_profile(&self, store: &Store, id: ProfileId) {
        self.clear_store(store, move || browser::post(Event::ProfileCleared(id)));
    }

    /// Delete a saved profile's data store: cleared first, then removed (WebKit refuses while a
    /// webview still uses it; its data is gone either way).
    pub fn delete_profile(&self, store: &Store) {
        let Store::Saved { id: uuid, .. } = store.clone() else { return };
        self.clear_store(store, move || {
            WebView::remove_data_store(&uuid, |r| {
                if r.is_err() {
                    browser::log("profiles: the data store is still in use; its data was cleared");
                }
            });
        });
    }

    pub fn create_ui_view(&self, generation: u64, surface: Surface, ui_dir: &str, background: Rgb) -> Res<()> {
        let (parent, script) = match surface {
            Surface::Sidebar => (&self.sidebar, HOST_SHIM.to_string()),
            Surface::SidebarToggle => (&self.sidebar_toggle, HOST_SHIM.to_string()),
            Surface::CommandBar => (&self.command, format!("{HOST_SHIM}\n{COMMAND_BLUR}")),
            // Along the top of its card, above the tab webviews there.
            Surface::Toolbar(pane) => (&self.panes[pane], HOST_SHIM.to_string()),
            Surface::Agent => (&self.agent, HOST_SHIM.to_string()),
            Surface::AgentDock => (&self.dock, HOST_SHIM.to_string()),
        };
        let dir = ui_dir.to_string();
        let (r, g, b) = background;
        let post = move |event| browser::post(Event::FromUiView(generation, Box::new(event)));
        let webview = WebViewBuilder::new()
            .with_bounds(wry_rect(Rect { left: 0, top: 0, right: 200, bottom: 200 }))
            .with_background_color((r, g, b, 255))
            .with_initialization_script_for_main_only(script, true)
            .with_custom_protocol(SCHEME.into(), move |_, request| serve_ui(&dir, &request))
            .with_ipc_handler(move |request: Request<String>| {
                if !request.uri().to_string().starts_with(surface.url()) {
                    return;
                }
                let msg = request.into_body();
                if surface == Surface::CommandBar && msg == DEACTIVATED {
                    post(Event::CommandBarDeactivated);
                } else {
                    post(Event::UiMessage(surface, msg));
                }
            })
            // The UI webview must only ever show our own pages; anything else opens as a tab.
            .with_navigation_handler(move |url| {
                if url.starts_with(UI_ORIGIN) {
                    return true;
                }
                post(Event::OpenInNewTab(url));
                false
            })
            .with_new_window_req_handler(move |url, _| {
                post(Event::OpenInNewTab(url));
                NewWindowResponse::Deny
            })
            .with_on_web_content_process_terminate_handler(move || post(Event::UiRendererExited(surface)))
            .with_devtools(cfg!(debug_assertions))
            .with_accept_first_mouse(true)
            // Making a webview must not bring the app to the front (focus is handled here).
            .with_focused(false)
            // Avoid exposing its temporary 200-point frame before setup_ui.
            .with_visible(false)
            .build_as_child(&Parent::of(parent))
            .map_err(|e| e.to_string())?;
        browser::post(Event::UiViewReady(generation, surface, Ok(View::new(webview, None, None))));
        Ok(())
    }

    /// A tab's webview, in its profile's data store (16).
    pub fn create_tab_view(&self, key: TabViewId, pane: usize, ui_dir: &str, background: Rgb, store: &Store) -> Res<()> {
        let config = tab_configuration(ui_dir, store)?;
        let view = build_tab_view(key, &self.panes[pane], config, background)?;
        browser::post(Event::TabViewReady(key, Ok(view)));
        Ok(())
    }

    /// Move a tab's webview into card pane `pane`.
    pub fn move_to_pane(&self, view: &View, pane: usize) -> Res<()> {
        let wk = &view.0.wk;
        if wk.isDescendantOf(&self.panes[pane]) {
            return Ok(());
        }
        let focused = self.focus_in(wk);
        wk.removeFromSuperview();
        self.panes[pane].addSubview(wk);
        if focused {
            view.focus();
        }
        Ok(())
    }

    /// Layout is in points already.
    pub fn scale(&self, dip: i32) -> i32 {
        dip
    }

    pub fn client_rect(&self) -> Rect {
        let size = self.root.bounds().size;
        Rect { left: 0, top: 0, right: size.width as i32, bottom: size.height as i32 }
    }

    /// A repeating timer; `Browser::on_timer(id)` runs each time until it's killed.
    pub fn set_timer(&self, id: TimerId, ms: u32) {
        let every = Duration::from_millis(ms as u64);
        TIMERS.with(|t| {
            let mut timers = t.borrow_mut();
            timers.retain(|timer| timer.id != id);
            timers.push(Timer { id, every, next: Instant::now() + every });
        });
    }

    pub fn kill_timer(&self, id: TimerId) {
        TIMERS.with(|t| t.borrow_mut().retain(|timer| timer.id != id));
    }

    pub fn close_window(&self) {
        request_quit();
    }

    pub fn set_title(&self, title: &str) {
        self.window.set_title(title);
    }

    /// The window, for a system dialog that belongs to it. Touch ID's sheet needs none.
    pub fn window_handle(&self) -> isize {
        0
    }

    pub fn is_minimized(&self) -> bool {
        self.window.is_minimized()
    }

    pub fn is_maximized(&self) -> bool {
        self.window.is_maximized()
    }

    /// The user is in this window: the app is in front and the window is its key window.
    pub fn window_active(&self) -> bool {
        let Some(mtm) = MainThreadMarker::new() else { return false };
        objc2_app_kit::NSApplication::sharedApplication(mtm).isActive() && self.ns_window.isKeyWindow()
    }

    /// A system notification for agent task `task`. True if its click will come back
    /// (`WorkerEvent::NotificationClicked`); false if the Dock icon bounced instead.
    pub fn notify(&self, title: &str, body: &str, task: u64) -> bool {
        notify::notify(title, body, task)
    }

    /// Bring the window forward (a notification was clicked).
    pub fn bring_to_front(&self) {
        // Started hidden (19): the window shows now.
        self.window.set_visible(true);
        self.window.set_minimized(false);
        self.window.set_focus();
    }

    #[allow(deprecated)]
    pub fn foreground_launch(&self) {
        NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread")).activateIgnoringOtherApps(true);
        self.bring_to_front();
    }

    /// The cursor, in points from the window's top left.
    pub fn cursor_pos(&self) -> (i32, i32) {
        let p = self.ns_window.mouseLocationOutsideOfEventStream();
        let height = self.root.bounds().size.height;
        (p.x as i32, (height - p.y) as i32)
    }

    pub fn left_button_down(&self) -> bool {
        NSEvent::pressedMouseButtons() & 1 != 0
    }

    /// Fill the screen in place (no new Space, no animation), like full screen on Windows.
    pub fn set_fullscreen(&mut self, on: bool) {
        if on {
            self.normal_placement.set(Some(self.current_placement()));
        }
        self.window.set_simple_fullscreen(on);
        if !on {
            self.normal_placement.set(None);
        }
        self.update_traffic_lights(!on);
    }

    fn current_placement(&self) -> (Rect, bool) {
        let scale = self.window.scale_factor();
        let position = self.window.outer_position().map(|p| p.to_logical::<f64>(scale)).unwrap_or(LogicalPosition::new(0.0, 0.0));
        let size = self.window.outer_size().to_logical::<f64>(scale);
        let (x, y) = (position.x as i32, position.y as i32);
        let rect = Rect { left: x, top: y, right: x + size.width as i32, bottom: y + size.height as i32 };
        (rect, self.window.is_maximized())
    }

    /// The window's place (in points, from the top left of the main screen), and whether
    /// it's zoomed.
    pub fn placement(&self) -> (Rect, bool) {
        self.normal_placement.get().unwrap_or_else(|| self.current_placement())
    }

    /// Put the (still hidden) window where it was last time, if that's on a screen now.
    pub fn restore_placement(&self, r: Rect) -> bool {
        let on_screen = self.window.available_monitors().any(|m| {
            let scale = m.scale_factor();
            let (p, s) = (m.position().to_logical::<f64>(scale), m.size().to_logical::<f64>(scale));
            let (x, y) = (r.left as f64, r.top as f64);
            x < p.x + s.width && x + r.width() as f64 > p.x && y < p.y + s.height && y + r.height() as f64 > p.y
        });
        if !on_screen {
            return false;
        }
        self.window.set_outer_position(LogicalPosition::new(r.left as f64, r.top as f64));
        self.window.set_inner_size(LogicalSize::new(r.width() as f64, r.height() as f64));
        true
    }

    pub fn set_frame_scene(&self, strips: Vec<browser::frame_scene::Strip>) {
        let images = strips.into_iter().filter_map(|strip| {
            Some((ns_rect(strip.rect), frame_image(strip.rect, strip.rgba)?))
        }).collect();
        self.root.ivars().replace(images);
        self.root.setNeedsDisplay(true);
    }

    pub fn set_pane_color(&self, pane: usize, rgb: Rgb) {
        self.panes[pane].set_color(rgb);
    }

    /// Move the cards and browser chrome together. `split_change` shows or hides the second card.
    pub fn move_panes(&self, cards: [Rect; 2], split_change: Option<bool>, divider: Option<Rect>, chrome: ChromeLayout) {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for (pane, r) in self.panes.iter().zip(cards) {
            pane.setFrame(ns_rect(r));
        }
        if let Some(show) = split_change {
            self.panes[1].setHidden(!show);
        }
        if let Some(r) = divider {
            self.move_split_divider(r);
        }
        self.split_divider.setHidden(divider.is_none());
        for ((corner, rect), pixels) in self.page_corners.iter().zip(chrome.page_corners).zip(chrome.corner_pixels) {
            corner.place(rect, chrome.color, pixels);
        }
        if self.sidebar_color.replace(chrome.color) != chrome.color {
            self.sidebar.set_color(chrome.color);
            self.agent.set_color(chrome.color);
            let (r, g, b) = chrome.color;
            self.window.set_background_color(Some((r, g, b, 255)));
        }
        self.agent.setFrame(ns_rect(chrome.agent));
        self.sidebar.setFrame(ns_rect(chrome.sidebar));
        self.sidebar_toggle.setFrame(ns_rect(chrome.toggle));
        CATransaction::commit();
    }

    pub fn move_split_divider(&self, line: Rect) {
        self.split_divider.place(line);
    }

    pub fn move_sidebar_overlay(&self, rect: Rect) {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.sidebar.setFrameOrigin(NSPoint::new(rect.left as f64, rect.top as f64));
        CATransaction::commit();
    }

    /// Run `Browser::animate` again at the next frame.
    pub fn request_animate(&self) {
        if ANIMATE_AT.get().is_none() {
            ANIMATE_AT.set(Some(Instant::now() + FRAME_INTERVAL));
        }
    }

    /// The native controls stay in place until the browser enters its content fullscreen.
    fn update_traffic_lights(&self, show: bool) {
        if self.traffic_lights_shown.replace(show) == show {
            return;
        }
        for kind in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            if let Some(button) = self.ns_window.standardWindowButton(kind) {
                button.setHidden(!show);
            }
        }
    }

    /// Put the command bar at `r`, or out of sight while it's closed (still rendering).
    pub fn place_command_bar(&self, r: Rect, shown: bool, dialog: bool) {
        if shown && dialog {
            self.dialog_backdrop.setFrame(self.root.bounds());
        }
        self.dialog_backdrop.setHidden(!shown || !dialog);
        let at = if shown { r } else { Rect { left: -20000, top: -20000, right: -20000 + r.width(), bottom: -20000 + r.height() } };
        self.command_frame.setFrame(ns_rect(at));
        self.command.setFrame(ns_rect(Rect { left: 0, top: 0, right: r.width(), bottom: r.height() }));
    }

    /// Put the agent's dock at `r`, or out of sight (still rendering).
    pub fn place_dock(&self, r: Rect, shown: bool) {
        let at = if shown { r } else { Rect { left: -20000, top: -20000, right: -20000 + r.width(), bottom: -20000 + r.height() } };
        self.dock.setFrame(ns_rect(at));
    }

    /// The dock is a view in the same window, so a click in it takes nothing from the page.
    pub fn dock_used(&self) {}

    pub fn show_command_window(&self) {}

    pub fn hide_command_window(&self) {}

    /// After the command bar is hidden: don't leave keyboard focus in it.
    pub fn command_window_hidden(&self) {
        if self.focus_in(&self.command) {
            self.ns_window.makeFirstResponder(None);
        }
    }

    /// The command bar has keyboard focus in the active window.
    pub fn command_bar_active(&self) -> bool {
        self.ns_window.isKeyWindow() && self.focus_in(&self.command)
    }

    fn focus_in(&self, view: &NSView) -> bool {
        let Some(responder) = self.ns_window.firstResponder() else { return false };
        match responder.downcast::<NSView>() {
            Ok(v) => v.isDescendantOf(view),
            Err(_) => false,
        }
    }
}

/// A file from the UI folder for `browser://ui/<path>`.
fn serve_ui(ui_dir: &str, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let file = ui_file(Path::new(ui_dir), request.uri().path());
    match file.as_ref().and_then(|f| std::fs::read(f).ok()) {
        Some(bytes) => Response::builder()
            .header("Content-Type", mime_type(file.as_deref().unwrap_or(Path::new(""))))
            .body(Cow::Owned(bytes))
            .unwrap_or_default(),
        None => Response::builder().status(404).body(Cow::Borrowed(&[][..])).unwrap_or_default(),
    }
}

/// The file a URL path names inside the UI folder. Nothing outside it can be named.
fn ui_file(ui_dir: &Path, path: &str) -> Option<PathBuf> {
    // Only the one leading slash: "//x" leaves an empty part, which is refused below.
    let path = path.strip_prefix('/').unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    if path.is_empty() || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('\\')) {
        return None;
    }
    Some(parts.iter().fold(ui_dir.to_path_buf(), |dir, p| dir.join(p)))
}

fn mime_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

// ------------------------------------------------------------------ webviews

// Popup configurations share their opener's content controller and scheme handlers.
// These delegates have configuration lifetime and route messages by their actual source view.
const TAB_IPC_SCRIPT: &str = r#"Object.defineProperty(window, 'ipc', {
    value: Object.freeze({ postMessage: function(s) { window.webkit.messageHandlers.ipc.postMessage(s) } })
});"#;

fn tab_view_at(address: usize) -> Option<TabViewId> {
    TAB_VIEWS.with(|views| views.borrow().iter().find(|(a, _)| *a == address).map(|(_, key)| *key))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrowserTabIpc"]
    struct TabIpc;

    unsafe impl NSObjectProtocol for TabIpc {}

    unsafe impl WKScriptMessageHandler for TabIpc {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            unsafe {
                let Some(view) = message.webView() else { return };
                let Some(key) = tab_view_at(Retained::as_ptr(&view) as usize) else { return };
                let Ok(body) = message.body().downcast::<NSString>() else { return };
                let Some(source) = message.frameInfo().request().URL().and_then(|url| url.absoluteString()) else { return };
                let body = body.to_string();
                let id = key.tab;
                match source.to_string().as_str() {
                    NEW_TAB_URL => key.post(Event::NewTabMessage(id, body)),
                    SETTINGS_URL => key.post(Event::SettingsMessage(id, body)),
                    LIBRARY_URL if message.frameInfo().isMainFrame() => key.post(Event::LibraryMessage(id, body)),
                    _ if body == USER_INPUT_MESSAGE => key.post(Event::TabUserInput(id)),
                    _ => {
                        if let Some(rest) = body.strip_prefix(ENTRY_MESSAGE).filter(|r| r.len() <= MAX_ENTRY_MESSAGE) {
                            key.post(Event::PageEntry(id, rest.to_string()));
                        }
                    }
                }
            }
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = String]
    #[name = "BrowserTabScheme"]
    struct TabScheme;

    unsafe impl NSObjectProtocol for TabScheme {}

    unsafe impl WKURLSchemeHandler for TabScheme {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start_task(&self, _webview: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            unsafe {
                let Some(url) = task.request().URL() else {
                    task.didFailWithError(&NSError::errorWithDomain_code_userInfo(&NSString::from_str("BrowserTabScheme"), 1, None));
                    return;
                };
                let response = url.absoluteString().and_then(|s| Request::builder().uri(s.to_string()).body(Vec::new()).ok())
                    .map(|request| serve_ui(self.ivars(), &request))
                    .unwrap_or_else(|| Response::builder().status(404).body(Cow::Borrowed(&[][..])).expect("404 response"));
                let mime = response.headers().get("Content-Type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream");
                let headers = NSDictionary::from_slices(&[&*NSString::from_str("Content-Type")], &[&*NSString::from_str(mime)]);
                let status = response.status().as_u16() as isize;
                let Some(native) = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                    NSHTTPURLResponse::alloc(), &url, status, None, Some(&headers),
                ) else {
                    task.didFailWithError(&NSError::errorWithDomain_code_userInfo(&NSString::from_str("BrowserTabScheme"), 1, None));
                    return;
                };
                task.didReceiveResponse(&native);
                task.didReceiveData(&NSData::from_vec(response.into_body().into_owned()));
                task.didFinish();
            }
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop_task(&self, _webview: &WKWebView, _task: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }
);

fn tab_configuration(ui_dir: &str, store: &Store) -> Res<Retained<WKWebViewConfiguration>> {
    let mtm = MainThreadMarker::new().ok_or("WebKit views must be built on the main thread")?;
    let config = unsafe { WKWebViewConfiguration::new(mtm) };
    let scheme = mtm.alloc::<TabScheme>().set_ivars(ui_dir.to_string());
    let scheme: Retained<TabScheme> = unsafe { msg_send![super(scheme), init] };
    unsafe {
        let store = match store {
            Store::Main => WKWebsiteDataStore::defaultDataStore(mtm),
            Store::Saved { id, .. } => WKWebsiteDataStore::dataStoreForIdentifier(&NSUUID::from_bytes(*id), mtm),
            Store::Temporary { .. } => WKWebsiteDataStore::nonPersistentDataStore(mtm),
        };
        config.setWebsiteDataStore(&store);
        config.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&*scheme)), &NSString::from_str(SCHEME));
    }
    Ok(config)
}

fn build_tab_view(key: TabViewId, parent: &NSView, config: Retained<WKWebViewConfiguration>, background: Rgb) -> Res<View> {
    let id = key.tab;
    let (r, g, b) = background;
    // Popups can inherit their opener's content controller. Use one per view so
    // lightweight research rules can never be applied to a user's other tab.
    let mtm = MainThreadMarker::new().ok_or("WebKit views must be built on the main thread")?;
    unsafe {
        let content = WKUserContentController::new(mtm);
        let ipc: Retained<TabIpc> = msg_send![mtm.alloc::<TabIpc>(), init];
        content.addScriptMessageHandler_name(ProtocolObject::from_ref(&*ipc), &NSString::from_str("ipc"));
        config.setUserContentController(&content);
    }
    let builder = WebViewBuilder::new().with_webview_configuration(config);
    let builder = match safari_user_agent() {
        Some(user_agent) => builder.with_user_agent(user_agent),
        None => builder,
    };
    let webview = builder
        .with_bounds(wry_rect(Rect { left: 0, top: 0, right: 200, bottom: 200 }))
        .with_background_color((r, g, b, 255))
        .with_initialization_script_for_main_only(TAB_IPC_SCRIPT, true)
        .with_document_title_changed_handler(move |_| key.post(Event::TabUpdated(id)))
        .with_devtools(true)
        .with_back_forward_navigation_gestures(true)
        .with_accept_first_mouse(true)
        .with_focused(false)
        .with_visible(false)
        .build_as_child(&Parent::of(parent))
        .map_err(|e| e.to_string())?;

    let wk = webview.webview();
    let inner = unsafe { wk.UIDelegate() }.ok_or("WebKit UI delegate is missing")?;
    let navigation = unsafe { wk.navigationDelegate() }.ok_or("WebKit navigation delegate is missing")?;
    let delegate = mtm.alloc::<TabWindowDelegate>().set_ivars(TabWindowIvars { key, inner, navigation, load: Default::default() });
    let delegate: Retained<TabWindowDelegate> = unsafe { msg_send![super(delegate), init] };
    unsafe {
        wk.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        wk.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
    Ok(View::new(webview, Some(key), Some(delegate)))
}

struct TabWindowIvars {
    key: TabViewId,
    inner: Retained<ProtocolObject<dyn WKUIDelegate>>,
    navigation: Retained<ProtocolObject<dyn WKNavigationDelegate>>,
    load: navigation::Navigation,
}

fn navigation_id(navigation: Option<&WKNavigation>) -> usize {
    navigation.map_or(0, |n| std::ptr::from_ref(n) as usize)
}

impl TabWindowIvars {
    fn stop(&self) {
        if self.load.stop() {
            self.key.post(Event::TabNavigationAborted(self.key.tab));
        }
    }

    fn failed(&self, navigation: Option<&WKNavigation>, error: &NSError) {
        let id = navigation_id(navigation);
        if navigation::is_cancellation(&error.domain().to_string(), error.code()) {
            if self.load.is_current(id) {
                self.stop();
            }
        } else if let Some(serial) = self.load.fail(id) {
            let url = error.userInfo().objectForKey(unsafe { NSURLErrorFailingURLErrorKey })
                .and_then(|u| u.downcast::<NSURL>().ok()).and_then(|u| u.absoluteString())
                .map(|s| s.to_string()).unwrap_or_default();
            self.key.post(Event::TabNavigationFailed(self.key.tab, serial, url));
        }
    }
}

fn is_attachment(disposition: &str) -> bool {
    disposition.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("attachment"))
}

fn download_policy(requested: bool, has_url: impl FnOnce() -> bool) -> Option<WKNavigationActionPolicy> {
    requested.then(|| if has_url() { WKNavigationActionPolicy::Download } else { WKNavigationActionPolicy::Cancel })
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabWindowIvars]
    #[name = "BrowserTabWindowDelegate"]
    struct TabWindowDelegate;

    // Wry still handles the file picker, media permissions and ordinary navigation.
    unsafe impl NSObjectProtocol for TabWindowDelegate {
        #[unsafe(method(respondsToSelector:))]
        fn responds_to_selector(&self, selector: Sel) -> bool {
            let own: bool = unsafe { msg_send![super(self), respondsToSelector: selector] };
            own || self.ivars().inner.respondsToSelector(selector) || self.ivars().navigation.respondsToSelector(selector)
        }
    }

    impl TabWindowDelegate {
        #[unsafe(method_id(forwardingTargetForSelector:))]
        fn forwarding_target(&self, selector: Sel) -> Option<Retained<AnyObject>> {
            // ProtocolObject has the same native object layout as AnyObject.
            let ivars = self.ivars();
            if ivars.inner.respondsToSelector(selector) {
                Some(unsafe { Retained::cast_unchecked(ivars.inner.clone()) })
            } else if ivars.navigation.respondsToSelector(selector) {
                Some(unsafe { Retained::cast_unchecked(ivars.navigation.clone()) })
            } else {
                None
            }
        }
    }

    unsafe impl WKNavigationDelegate for TabWindowDelegate {
        // Wry reports commit and success only. WebKit can instead fail before
        // commit (offline, DNS, TLS) or while loading the committed document.
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn provisional(&self, _view: &WKWebView, nav: Option<&WKNavigation>) {
            let ivars = self.ivars();
            if ivars.load.start(navigation_id(nav)) {
                ivars.key.post(Event::TabProvisional(ivars.key.tab));
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn commit(&self, view: &WKWebView, nav: Option<&WKNavigation>) {
            if self.ivars().load.commit(navigation_id(nav)) {
                let key = self.ivars().key;
                let url = unsafe { view.URL() }.and_then(|url| url.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
                key.post(Event::TabNavigating(key.tab, url));
                // Wry also flushes scripts queued before the first commit.
                unsafe { self.ivars().navigation.webView_didCommitNavigation(view, nav) };
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finish(&self, _view: &WKWebView, nav: Option<&WKNavigation>) {
            if self.ivars().load.finish(navigation_id(nav)) {
                let key = self.ivars().key;
                key.post(Event::TabLoaded(key.tab));
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn provisional_failure(&self, _view: &WKWebView, nav: Option<&WKNavigation>, error: &NSError) {
            self.ivars().failed(nav, error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failure(&self, _view: &WKWebView, nav: Option<&WKNavigation>, error: &NSError) {
            self.ivars().failed(nav, error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_terminated(&self, _view: &WKWebView) {
            let ivars = self.ivars();
            ivars.load.crash();
            ivars.key.post(Event::TabCrashed(ivars.key.tab));
        }

        // Wry cancels explicit download links unless its own URL-based
        // download handler is installed. Route them directly to WKDownload.
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn action_policy(
            &self,
            view: &WKWebView,
            action: &WKNavigationAction,
            decide: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let requested = action.respondsToSelector(objc2::sel!(shouldPerformDownload)) && unsafe { action.shouldPerformDownload() };
            if let Some(policy) = download_policy(requested, || unsafe { action.request() }.URL().is_some()) {
                decide.call((policy,));
            } else {
                unsafe { self.ivars().navigation.webView_decidePolicyForNavigationAction_decisionHandler(view, action, decide) };
            }
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _view: &WKWebView, _action: &WKNavigationAction, download: &WKDownload) {
            files::attach_download(download, self.ivars().key.tab);
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(&self, _view: &WKWebView, _response: &WKNavigationResponse, download: &WKDownload) {
            files::attach_download(download, self.ivars().key.tab);
        }

        // Wry otherwise allows any displayable MIME type, even an MP3 or PDF sent as an attachment.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn response_policy(
            &self,
            webview: &WKWebView,
            response: &WKNavigationResponse,
            decide: &block2::DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let native = unsafe { response.response() };
            let attachment = native.downcast_ref::<NSHTTPURLResponse>()
                .and_then(|http| http.valueForHTTPHeaderField(&NSString::from_str("Content-Disposition")))
                .is_some_and(|header| is_attachment(&header.to_string()));
            if attachment || !unsafe { response.canShowMIMEType() } {
                // The response becomes a download without committing a page.
                // A subframe's attachment must not stop the top-level load.
                if unsafe { response.isForMainFrame() } && self.ivars().load.is_provisional() {
                    self.ivars().stop();
                }
                decide.call((WKNavigationResponsePolicy::Download,));
            } else {
                unsafe { self.ivars().navigation.webView_decidePolicyForNavigationResponse_decisionHandler(webview, response, decide) };
            }
        }
    }

    unsafe impl WKUIDelegate for TabWindowDelegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_popup(
            &self,
            opener: &WKWebView,
            config: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            unsafe { opener.superview() }.and_then(|parent| {
                let url = unsafe { action.request() }.URL().and_then(|u| u.absoluteString())
                    .map(|s| s.to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "about:blank".into());
                let key = TabViewId::new(browser::next_tab_id());
                let result = build_tab_view(key, &parent, config.retain(), (255, 255, 255));
                let native = result.as_ref().ok().map(|view| Retained::into_super(view.0.wk.clone()));
                browser::post(Event::PopupReady(self.ivars().key, key, url, result));
                native
            })
        }

        #[unsafe(method(webViewDidClose:))]
        fn close_popup(&self, _webview: &WKWebView) {
            let key = self.ivars().key;
            key.post(Event::TabCloseRequested(key.tab));
        }
    }
);

struct ObserverIvars {
    webview: Retained<WryWebView>,
    tab: TabViewId,
}

define_class!(
    /// Tells the browser when a tab's address or back/forward state changes (WebView2's
    /// `SourceChanged` and `HistoryChanged`). Titles come from wry.
    #[unsafe(super(NSObject))]
    #[ivars = ObserverIvars]
    #[name = "BrowserPageObserver"]
    struct PageObserver;

    impl PageObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value_for_key_path(
            &self,
            _key_path: Option<&NSString>,
            _of_object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            let key = self.ivars().tab;
            key.post(Event::TabUpdated(key.tab));
        }
    }

    unsafe impl NSObjectProtocol for PageObserver {}
);

const OBSERVED_KEYS: [&str; 3] = ["URL", "canGoBack", "canGoForward"];

impl PageObserver {
    fn new(webview: Retained<WryWebView>, tab: TabViewId) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ObserverIvars { webview, tab });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        for key in OBSERVED_KEYS {
            unsafe {
                this.ivars().webview.addObserver_forKeyPath_options_context(
                    &this,
                    &NSString::from_str(key),
                    NSKeyValueObservingOptions::New,
                    null_mut(),
                );
            }
        }
        this
    }
}

impl Drop for PageObserver {
    fn drop(&mut self) {
        for key in OBSERVED_KEYS {
            unsafe { self.ivars().webview.removeObserver_forKeyPath(self, &NSString::from_str(key)) };
        }
    }
}

struct ViewInner {
    resources: resources::Resources,
    webview: WebView,
    wk: Retained<WryWebView>,
    _observer: Option<Retained<PageObserver>>,
    window_delegate: Option<Retained<TabWindowDelegate>>,
}

impl Drop for ViewInner {
    fn drop(&mut self) {
        if self.window_delegate.is_some() {
            unsafe {
                self.wk.setUIDelegate(None);
                self.wk.setNavigationDelegate(None);
            }
        }
        // Its address may be reused, so it must not be mistaken for the tab any more.
        let address = Retained::as_ptr(&self.wk) as usize;
        TAB_VIEWS.with(|t| t.borrow_mut().retain(|(a, _)| *a != address));
    }
}

/// One WebKit webview.
#[derive(Clone)]
pub struct View(Rc<ViewInner>);

impl View {
    fn new(webview: WebView, tab: Option<TabViewId>, window_delegate: Option<Retained<TabWindowDelegate>>) -> View {
        let wk = webview.webview();
        // The browser lays out every child in a flipped pane. Wry's flexible Y margin can
        // move a child after layout when its pane grows (notably the command bar and split).
        wk.setAutoresizingMask(NSAutoresizingMaskOptions::empty());
        let observer = tab.map(|id| PageObserver::new(wk.clone(), id));
        if let Some(id) = tab {
            TAB_VIEWS.with(|t| t.borrow_mut().push((Retained::as_ptr(&wk) as usize, id)));
        }
        View(Rc::new(ViewInner { resources: resources::Resources::default(), webview, wk, _observer: observer, window_delegate }))
    }

    /// Set up when it was made.
    pub fn configure_ui(&self, _generation: u64, surface: Surface, _ui_dir: &str, _background: Rgb) -> Res<()> {
        if surface.is_window_chrome() {
            unsafe { self.0.wk.setAllowsMagnification(false) };
        }
        Ok(())
    }

    /// Set up when it was made.
    pub fn configure_tab(&self, key: TabViewId, _ui_dir: &str) -> Res<()> {
        self.0.resources.navigation.bind(key);
        Ok(())
    }

    fn tab_delegate(&self) -> Option<&TabWindowIvars> {
        self.0.window_delegate.as_ref().map(|d| d.ivars())
    }

    pub fn navigate(&self, url: &str) -> Res<()> {
        // Wry unwraps NSURL and discards WKWebView's nullable result. An
        // invalid address must neither abort the app nor strand a new tab.
        let native = NSURL::URLWithString(&NSString::from_str(url)).filter(|url| url.scheme().is_some())
            .ok_or("Invalid page address")?;
        if let Some(tab) = self.tab_delegate() {
            tab.load.supersede();
        }
        if self.0.resources.navigation.defer(url) { return Ok(()); }
        let request = NSURLRequest::requestWithURL(&native);
        self.track_navigation(unsafe { self.0.wk.loadRequest(&request) })
    }

    fn track_navigation(&self, navigation: Option<Retained<WKNavigation>>) -> Res<()> {
        let nav = navigation.ok_or("WebKit could not start navigation")?;
        if let Some(tab) = self.tab_delegate() {
            tab.load.request(navigation_id(Some(&nav)));
        }
        Ok(())
    }

    pub fn page_zoom(&self) -> f64 {
        unsafe { self.0.wk.pageZoom() }
    }

    pub fn set_page_zoom(&self, zoom: f64) {
        unsafe { self.0.wk.setPageZoom(zoom) };
    }

    pub fn reload(&self) {
        let _ = self.try_reload();
    }

    pub fn take_navigation_abort(&self) -> bool {
        let deferred = self.0.resources.navigation.take_abort();
        self.tab_delegate().is_some_and(|tab| tab.load.take_abort()) || deferred
    }

    pub fn take_navigation_failure(&self, serial: u64) -> bool {
        self.tab_delegate().is_some_and(|tab| tab.load.take_failure(serial))
    }

    pub fn has_committed_page(&self) -> bool {
        self.tab_delegate().is_some_and(|tab| tab.load.has_page())
    }

    pub fn try_reload(&self) -> Res<()> {
        if self.0.resources.navigation.reload_pending() { return Ok(()); }
        self.track_navigation(unsafe { self.0.wk.reload() })
    }

    pub fn stop(&self) {
        self.0.resources.navigation.cancel();
        if let Some(tab) = self.tab_delegate() {
            tab.stop();
        }
        unsafe { self.0.wk.stopLoading() };
    }

    pub fn back(&self) {
        self.0.resources.navigation.supersede();
        let _ = self.track_navigation(unsafe { self.0.wk.goBack() });
    }

    pub fn forward(&self) {
        self.0.resources.navigation.supersede();
        let _ = self.track_navigation(unsafe { self.0.wk.goForward() });
    }

    /// Bounds relative to the webview's pane.
    pub fn set_bounds(&self, r: Rect) {
        let frame = ns_rect(r);
        if self.0.wk.frame() != frame {
            self.0.wk.setFrame(frame);
        }
    }

    pub fn set_visible(&self, visible: bool) {
        let wk = &self.0.wk;
        if wk.isHidden() == visible {
            wk.setHidden(!visible);
        }
    }

    /// Only needed with `HOLD_OUTGOING_TABS`.
    pub fn send_to_back(&self) {}

    pub fn set_background(&self, (r, g, b): Rgb) {
        let _ = self.0.webview.set_background_color((r, g, b, 255));
    }

    pub fn focus(&self) {
        // A queued action may outlive a tab or arrive while moving between
        // split panes. Wry unwraps the optional window on this path.
        let wk = &self.0.wk;
        if let Some(window) = wk.window() && !wk.isHiddenOrHasHiddenAncestor() {
            window.makeFirstResponder(Some(wk));
        }
    }

    pub fn close(&self) {
        if self.tab_delegate().is_some() {
            unsafe {
                self.0.wk.setUIDelegate(None);
                self.0.wk.setNavigationDelegate(None);
                self.0.wk.stopLoading();
            }
        }
        self.set_visible(false);
        self.0.wk.removeFromSuperview();
    }

    /// The page receives it as a `message` event whose `data` is the parsed JSON (see
    /// `HOST_SHIM`).
    pub fn post_json(&self, json: &str) {
        let _ = self.0.webview.evaluate_script(&format!("window.__browserReceive && window.__browserReceive({json})"));
    }

    pub fn eval(&self, js: &str) {
        let _ = self.0.webview.evaluate_script(js);
    }

    /// Run a script and post `event(id, result)`, the result as JSON.
    pub fn eval_with_result(&self, js: &str, id: TabId, event: impl Fn(TabId, String) -> Event + Send + 'static) {
        let _ = self.0.webview.evaluate_script_with_callback(js, move |result| browser::post(event(id, result)));
    }

    /// Run a script and post `Event::Script(req, result)`, the result as JSON.
    pub fn eval_request(&self, js: &str, req: u64) {
        let posted = self.0.webview.evaluate_script_with_callback(js, move |result| browser::post(Event::Script(req, Ok(result))));
        if let Err(e) = posted {
            browser::post(Event::Script(req, Err(e.to_string())));
        }
    }

    /// WebKit has no DevTools protocol to call; the agent clicks and types from the page script.
    pub fn cdp(&self, _method: &str, _params: &str, _req: u64) -> bool {
        false
    }

    /// Nothing to resume: pages are never frozen here (`try_suspend`).
    pub fn resume(&self) {}

    pub fn state(&self) -> PageState {
        let wk = &self.0.wk;
        // WebKit may publish a provisional URL while the previous document
        // is still interactive. Wait for commit to change that page's address.
        let provisional = self.tab_delegate().is_some_and(|tab| tab.load.is_provisional());
        unsafe {
            PageState {
                url: if provisional { None } else { self.0.webview.url().ok() },
                title: wk.title().map(|t| t.to_string()),
                can_back: Some(wk.canGoBack()),
                can_forward: Some(wk.canGoForward()),
                // WebKit doesn't say whether a page plays sound, or let it be muted.
                audible: None,
                muted: None,
                // Asked from the page instead (FAVICON_SCRIPT).
                favicon: None,
            }
        }
    }

    pub fn toggle_mute(&self) {}

    /// WebKit manages background pages' memory itself.
    pub fn set_memory_target(&self, _visible: bool) {}

    /// WebKit has no way to freeze a page; it throttles hidden ones itself.
    pub fn try_suspend(&self, _key: TabViewId) -> bool {
        false
    }

    pub fn exit_fullscreen(&self) {
        let wk = &self.0.wk;
        // Closing every presentation unconditionally would also dismiss picture-in-picture.
        if wk.respondsToSelector(objc2::sel!(fullscreenState))
            && matches!(unsafe { wk.fullscreenState() }, WKFullscreenState::EnteringFullscreen | WKFullscreenState::InFullscreen)
        {
            unsafe { wk.closeAllMediaPresentationsWithCompletionHandler(None) };
        } else {
            // Older WebKit and native video controls can present independently of the document.
            self.eval(r#"(() => {
                if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
                else if (document.webkitFullscreenElement) document.webkitExitFullscreen();
                else for (const video of document.querySelectorAll("video")) {
                    if (video.webkitPresentationMode === "fullscreen") video.webkitExitFullscreen();
                }
            })()"#);
        }
    }

    /// WebKit shows a page's full screen element in its own window.
    pub fn contains_fullscreen(&self) -> Option<bool> {
        None
    }

    pub fn notify_parent_moved(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_downloads_bypass_wrys_url_based_download_handlers() {
        use objc2::ClassType;
        // Registration alone can be checked without opening a WKWebView.
        let delegate = TabWindowDelegate::class();
        for selector in [
            objc2::sel!(webView:decidePolicyForNavigationAction:decisionHandler:),
            objc2::sel!(webView:navigationAction:didBecomeDownload:),
            objc2::sel!(webView:navigationResponse:didBecomeDownload:),
        ] {
            assert!(delegate.instance_method(selector).is_some());
        }
        assert_eq!(download_policy(true, || true), Some(WKNavigationActionPolicy::Download));
        assert_eq!(download_policy(true, || false), Some(WKNavigationActionPolicy::Cancel));
        assert_eq!(download_policy(false, || unreachable!()), None);
    }

    #[test]
    fn only_attachment_dispositions_override_inline_playback() {
        assert!(is_attachment("attachment; filename=\"car-engine.mp3\""));
        assert!(is_attachment(" Attachment ; filename*=UTF-8''song.mp3"));
        assert!(is_attachment("ATTACHMENT"));
        assert!(!is_attachment("inline; filename=\"attachment.mp3\""));
        assert!(!is_attachment("attachment-preview"));
        assert!(!is_attachment(""));
    }

    #[test]
    fn menu_items_map_to_commands() {
        assert!(matches!(menu_command("newTab"), Some(Command::NewTab)));
        assert!(matches!(menu_command("searchTabs"), Some(Command::NewTab)));
        assert!(matches!(menu_command("copyTabUrl"), Some(Command::CopyTabUrl)));
        assert!(matches!(menu_command("toggleAgent"), Some(Command::ToggleAgent)));
        assert!(matches!(menu_command("askSelection"), Some(Command::AskSelection)));
        assert!(matches!(menu_command("tab:0"), Some(Command::SelectTab(0))));
        assert!(matches!(menu_command("tab:last"), Some(Command::SelectTab(usize::MAX))));
        assert!(matches!(menu_command("space:8"), Some(Command::SelectSpace(8))));
        assert!(menu_command("space:x").is_none());
        assert!(menu_command("about").is_none());
    }

    #[test]
    fn ui_files_stay_inside_the_ui_folder() {
        let dir = Path::new("/ui");
        assert_eq!(ui_file(dir, "/chrome.html"), Some(PathBuf::from("/ui/chrome.html")));
        assert_eq!(ui_file(dir, "/a/b.css"), Some(PathBuf::from("/ui/a/b.css")));
        assert_eq!(ui_file(dir, "/../secret"), None);
        assert_eq!(ui_file(dir, "/a/../../secret"), None);
        assert_eq!(ui_file(dir, "/"), None);
        assert_eq!(ui_file(dir, "//etc/passwd"), None);
        assert_eq!(mime_type(Path::new("x/chrome.js")), "text/javascript; charset=utf-8");
    }
}
