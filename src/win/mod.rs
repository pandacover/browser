//! Windows: a Win32 window around Microsoft Edge WebView2 webviews.
//!
//! One shared WebView2 environment (one browser process, GPU process and network process;
//! each tab gets its own renderer). The window has no title bar (`frame.rs`); the sidebar,
//! the page cards and the split's second card are child "panes", and the command bar is a
//! popup window owned by the main window. Each card pane holds its toolbar's webview along
//! its top and, below it, one host window per tab.
//!
//! WebView2 callbacks only queue a `browser::Event` and post `WM_APP_EVENT`; the window
//! procedure drains the queue.

mod files;
mod frame;
mod login;
mod notify;
mod resources;

pub use login::set_start_at_login;

pub use files::downloads_dir;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
};

use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::{
                ClientToScreen, CreateSolidBrush, GetMonitorInfoW, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
                MONITORINFO, MonitorFromRect, MonitorFromWindow, ScreenToClient,
            },
        },
        System::{
            Com::*,
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        },
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::*,
};
// Both glob imports above export these; we want the Windows ones.
use windows::core::{Error, Result};

use crate::{
    browser::{
        self, ChromeLayout, Command, ENTRY_MESSAGE, Event, FRAME_MESSAGE, MAX_ENTRY_MESSAGE, PageState, ProfileId, Rect, Store, Support,
        Surface, TabId, TabViewId, TimerId, USER_INPUT_MESSAGE, VoiceInput, WindowAction,
    },
    session, voice,
    theme::{Palette, Rgb},
};

/// Errors the shared browser code sees.
type Res<T> = std::result::Result<T, String>;

const WM_APP_EVENT: u32 = WM_APP + 1;
// Private main-window timers, separate from Browser's small numeric IDs.
const TIMER_EVENT: usize = WM_APP_EVENT as usize;
const WM_APP_ANIMATE: u32 = WM_APP + 2;
const TIMER_ANIMATE: usize = WM_APP_ANIMATE as usize;
const FRAME_MS: u32 = 16;

const CLASS_NAME: PCWSTR = w!("BrowserWindow");
// Resource 1 is the application icon declared by build.rs.
const APP_ICON: PCWSTR = PCWSTR(1 as *const u16);
const MIN_WIDTH_DIP: i32 = 480;
const MIN_HEIGHT_DIP: i32 = 320;

const UI_HOST: &str = "browser.ui";
pub const UI_ORIGIN: &str = "https://browser.ui/";
pub const UI_URL: &str = "https://browser.ui/chrome.html";
pub const COMMAND_URL: &str = "https://browser.ui/command.html";
pub const SIDEBAR_TOGGLE_URL: &str = "https://browser.ui/sidebar-toggle.html";
pub const TOOLBAR_URL: &str = "https://browser.ui/toolbar.html";
pub const NEW_TAB_URL: &str = "https://browser.ui/newtab.html";
pub const SETTINGS_URL: &str = "https://browser.ui/settings.html";
pub const LIBRARY_URL: &str = "https://browser.ui/library.html";
pub const BRAND_ICON_URL: &str = "https://browser.ui/brand-icon.png";
pub const AGENT_URL: &str = "https://browser.ui/agent.html";
/// Strip along the top edge that resizes the window. Webviews start below it, because
/// the window only sees the mouse where no webview covers it.
pub const TOP_RESIZE_DIP: i32 = 4;
/// Moving the divider previews the new size. WebView2 gets its new bounds on release.
pub const LIVE_SPLIT_RESIZE: bool = false;
/// WebView2 can mute a page (agent tabs start muted).
pub const CAN_MUTE: bool = true;
/// A webview that is shown again has no picture until its page draws, and WebView2 fills it
/// with its background color meanwhile. So when one tab replaces another, the outgoing tab
/// stays on top until the incoming one (underneath it) says it has drawn
/// (`Browser::sync_views`).
pub const HOLD_OUTGOING_TABS: bool = true;
/// WebView2 reports favicons itself (`FaviconChanged`), so pages aren't asked.
pub const FAVICON_SCRIPT: Option<&str> = None;

/// The shared WebView2 environment.
pub type Env = ICoreWebView2Environment;

thread_local! {
    static MAIN_HWND: Cell<HWND> = Cell::new(HWND::default());
    /// The hold-to-talk key (Ctrl+Space) is down.
    static TALK_KEY: Cell<bool> = const { Cell::new(false) };
}

/// The main window again, for waking it from worker threads (posting to a window is safe from
/// any thread; the `HWND` type itself isn't `Send`).
static MAIN_HWND_ANY: AtomicIsize = AtomicIsize::new(0);
static WAKE_PENDING: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn run_with_urls(mut urls: Vec<String>) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let hidden = crate::agent::routines::take_background(&mut urls);
    run(urls, hidden)
}

pub fn run(urls: Vec<String>, hidden: bool) -> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let palette = Palette::new(system_uses_dark_mode());
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(instance), APP_ICON)?;
        let small_icon = HICON(LoadImageW(Some(instance), APP_ICON, IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED)?.0);
        // Paint empty areas in the UI's own color so there is no white flash on start.
        let background = HBRUSH(CreateSolidBrush(colorref(palette.strip)).0);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon,
            hIconSm: small_icon,
            hbrBackground: background,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(Error::from_thread().into());
        }
        frame::register_classes(instance, background, Some(popup_proc))?;

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS_NAME,
            w!("New Tab"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            None,
        )?;
        MAIN_HWND.with(|h| h.set(hwnd));
        MAIN_HWND_ANY.store(hwnd.0 as isize, Ordering::Release);

        // Size the window for the monitor's DPI (CW_USEDEFAULT ignores scaling).
        let dpi = GetDpiForWindow(hwnd) as i32;
        let scale = |v: i32| v * dpi / 96;
        let mut initial = RECT::default();
        GetWindowRect(hwnd, &mut initial)?;
        let mut rect = Rect {
            left: initial.left, top: initial.top,
            right: initial.left + scale(1280), bottom: initial.top + scale(820),
        };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            rect = fit_window(rect, from_rect(info.rcWork));
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            // FRAMECHANGED applies our WM_NCCALCSIZE (no title bar) right away.
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        apply_to_window(hwnd, &palette);

        let host = Host::new(hwnd, &palette)?;
        // Puts the window back where it was last time (if the session is restored).
        let maximized = browser::start(host, urls, palette)?;

        if hidden {
            login::add_icon(hwnd, small_icon);
        } else {
            let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWDEFAULT });
        }

        let mut msg = MSG::default();
        let result = loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => break Err(Error::from_thread()),
                0 => break Ok(()),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };
        CoUninitialize();
        result?;
    }
    Ok(())
}

// WM_ERASEBKGND can run while the browser is positioning its child windows.
thread_local! {
    static FRAME_SCENE: RefCell<Vec<browser::frame_scene::Strip>> = const { RefCell::new(Vec::new()) };
}

fn paint_scene(wparam: WPARAM) {
    use windows::Win32::Graphics::Gdi::*;
    FRAME_SCENE.with_borrow(|strips| {
        let dc = HDC(wparam.0 as _);
        for strip in strips {
            let r = strip.rect;
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: r.width(), biHeight: -r.height(),
                    biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default()
                }, ..Default::default()
            };
            unsafe {
                SetDIBitsToDevice(dc, r.left, r.top, r.width() as u32, r.height() as u32,
                    0, 0, 0, r.height() as u32, strip.rgba.as_ptr().cast(), &info, DIB_RGB_COLORS);
            }
        }
    });
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_APP_EVENT | WM_TIMER if msg == WM_APP_EVENT || wparam.0 == TIMER_EVENT => {
                // Posted messages outrank input. Yield once to a low-priority timer when
                // input is waiting. A nested COM pump can also run while Browser is borrowed,
                // in which case immediate reposting would spin until the outer call returns.
                let timer = msg == WM_TIMER;
                let busy = !browser::with_browser(|_| {});
                let yield_input = !timer && GetQueueStatus(QS_INPUT) >> 16 != 0;
                if (busy || yield_input) && SetTimer(Some(hwnd), TIMER_EVENT, USER_TIMER_MINIMUM, None) != 0 {
                    return LRESULT(0);
                }
                if timer {
                    let _ = KillTimer(Some(hwnd), TIMER_EVENT);
                }
                // A callback during the drain must be able to schedule the next batch.
                WAKE_PENDING.store(false, Ordering::Release);
                browser::drain_events();
                LRESULT(0)
            }
            WM_APP_ANIMATE | WM_TIMER if msg == WM_APP_ANIMATE || wparam.0 == TIMER_ANIMATE => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIMATE);
                if !browser::with_browser(|b| b.animate()) {
                    schedule_animation(hwnd);
                }
                LRESULT(0)
            }
            login::WM_APP_TRAY => {
                login::on_message(hwnd, wparam, lparam);
                LRESULT(0)
            }
            WM_NCCALCSIZE => frame::on_nccalcsize(hwnd, wparam, lparam),
            WM_NCHITTEST => frame::on_nchittest(hwnd, wparam, lparam),
            WM_ERASEBKGND => {
                let result = frame::pane_proc(hwnd, msg, wparam, lparam);
                paint_scene(wparam);
                result
            }
            WM_SIZE => {
                browser::with_browser_or_defer(|b| b.on_resize());
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xffff) as i16 as i32;
                browser::with_browser(|b| b.on_mouse_move(x));
                LRESULT(0)
            }
            WM_MOVE => {
                browser::with_browser(|b| b.on_move());
                LRESULT(0)
            }
            WM_DPICHANGED => {
                // Windows suggests a new window rect for the new monitor's DPI; WebView2
                // rescales its own content automatically.
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(hwnd) as i32;
                info.ptMinTrackSize.x = MIN_WIDTH_DIP * dpi / 96;
                info.ptMinTrackSize.y = MIN_HEIGHT_DIP * dpi / 96;
                LRESULT(0)
            }
            WM_SETFOCUS => {
                browser::with_browser(|b| b.on_window_focus());
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if GetFocus() == hwnd => {
                // With no live page (for instance during tab creation) there is
                // no WebView accelerator handler to receive Ctrl+L or Ctrl+W.
                if let Some(cmd) = command_for_key(VIRTUAL_KEY(wparam.0 as u16)) {
                    browser::post(Event::Command(cmd));
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            // Switching to another app: the hold-to-talk key's release would go there.
            WM_ACTIVATEAPP => {
                if wparam.0 == 0 {
                    TALK_KEY.set(false);
                    browser::post(Event::Voice(VoiceInput::Blur));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_TIMER => {
                browser::with_browser(|b| b.on_timer(wparam.0));
                LRESULT(0)
            }
            WM_CLOSE => {
                let close = match browser::prepare_quit() {
                    Ok(()) => true,
                    Err(error) => {
                        let message = format!("{error}\n\nClose Browser anyway?");
                        MessageBoxW(Some(hwnd), &HSTRING::from(message), w!("Browser storage"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES
                    }
                };
                if close {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                MAIN_HWND_ANY.store(0, Ordering::Release);
                MAIN_HWND.set(HWND::default());
                WAKE_PENDING.store(false, Ordering::Release);
                login::remove_icon(hwnd);
                browser::shutdown();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// The command bar's window. Losing activation (a click on the page, Alt+Tab) closes it.
extern "system" fn popup_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        // Alt+F4 goes to the active top-level window. Destroying an owned popup
        // alone would strand its WebView and break every subsequent Ctrl+L.
        unsafe {
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                let _ = PostMessageW(Some(owner), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return LRESULT(0);
    }
    if msg == WM_ACTIVATE && (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
        browser::post(Event::CommandBarDeactivated);
    }
    frame::popup_default(hwnd, msg, wparam, lparam)
}

/// Wake the window procedure to drain the event queue.
pub fn wake() {
    wake_any_thread();
}

// Every wake drains the same queues. A burst of callbacks needs only one posted
// message, even when some of them come from background threads.
fn post_once(pending: &AtomicBool, post: impl FnOnce() -> bool) {
    if !pending.swap(true, Ordering::AcqRel) && !post() {
        pending.store(false, Ordering::Release);
    }
}

/// Wake the window procedure from another thread (`browser::post_from_worker`).
pub fn wake_any_thread() {
    let raw = MAIN_HWND_ANY.load(Ordering::Acquire);
    if raw != 0 {
        post_once(&WAKE_PENDING, || unsafe {
            PostMessageW(Some(HWND(raw as *mut _)), WM_APP_EVENT, WPARAM(0), LPARAM(0)).is_ok()
        });
    }
}

fn schedule_animation(hwnd: HWND) {
    unsafe {
        if SetTimer(Some(hwnd), TIMER_ANIMATE, FRAME_MS, None) == 0 {
            let _ = PostMessageW(Some(hwnd), WM_APP_ANIMATE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn allow_launch_foreground(pid: u32) {
    unsafe { let _ = AllowSetForegroundWindow(pid); }
}

fn primary_button_down() -> bool {
    unsafe {
        // GetAsyncKeyState reports physical buttons even with left-handed settings.
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(button.0 as i32) < 0
    }
}

/// Window commands from the UI. They aren't posted as messages because WebView2 can swallow
/// posted WM_SYSCOMMANDs while it moves focus into a page.
pub fn run_window_actions(actions: Vec<WindowAction>) {
    let hwnd = MAIN_HWND.with(|h| h.get());
    let syscommand = |cmd: u32| unsafe {
        SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(cmd as usize)), Some(LPARAM(0)));
    };
    for action in actions {
        if MAIN_HWND.get() != hwnd || hwnd.is_invalid() {
            break;
        }
        match action {
            WindowAction::Minimize => syscommand(SC_MINIMIZE),
            WindowAction::Maximize => syscommand(SC_MAXIMIZE),
            WindowAction::Restore => syscommand(SC_RESTORE),
            WindowAction::Close => syscommand(SC_CLOSE),
            WindowAction::Drag => unsafe {
                // The WebView message may arrive after button-up or Alt+Tab. Starting
                // a modal move then leaves it waiting for a release that already ran.
                let mut pt = POINT::default();
                if GetForegroundWindow() != hwnd || !primary_button_down() || GetCursorPos(&mut pt).is_err() {
                    continue;
                }
                let _ = ReleaseCapture();
                let lparam = ((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize);
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(lparam)));
            },
            WindowAction::PickFolder => files::pick_folder(hwnd),
            WindowAction::PickArc(kind) => files::pick_arc(hwnd, kind),
            WindowAction::OpenFile(path) => files::open(hwnd, &path),
            WindowAction::RevealFile(path) => files::reveal(&path),
        }
    }
}

pub fn fatal(msg: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(msg), w!("Browser"), MB_OK | MB_ICONERROR);
        PostQuitMessage(1);
    }
}

/// Start the shared WebView2 environment; `Event::EnvironmentReady` follows.
pub fn start_environment(generation: u64) -> Res<()> {
    let user_data = session::user_data_dir();
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        // Thin scrollbars that appear over the page, like Edge's.
        options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
        // Chromium's native occlusion tracking can mark a window it thinks nobody can see
        // (cloaked, off screen, covered by other apps) as hidden, and then its pages stop
        // drawing and their animation frames stop. The closed command bar is such a window
        // (cloaked and parked off screen, so it can open instantly), and its page must draw
        // before it is revealed. Not yet confirmed to apply to WebView2's windows: if the
        // "no present" log line in `Browser::on_timer` never shows up without this, it can go.
        // Minimizing still stops the tabs drawing (`Browser::on_resize`).
        options.set_additional_browser_arguments("--disable-features=CalculateNativeWinOcclusion".to_string());
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
        let ready = hr.and_then(|_| env.ok_or_else(|| Error::from(E_POINTER))).and_then(|env| {
            let env5 = env.cast::<ICoreWebView2Environment5>()?;
            let mut token = 0;
            unsafe {
                env5.add_BrowserProcessExited(
                    &BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
                        // The Browser ignores stale generations and is already gone at shutdown.
                        browser::post(Event::BrowserProcessExited(generation));
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            Ok(env)
        });
        browser::post(Event::EnvironmentReady(generation, ready.map_err(|e| {
            format!(
                "Could not start the Microsoft Edge WebView2 runtime.\n\n{e}\n\n\
                 Install it from https://developer.microsoft.com/microsoft-edge/webview2/"
            )
        })));
        Ok(())
    }));
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(user_data.as_os_str()), &options, &handler)
    }
    .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ theme

fn colorref((r, g, b): Rgb) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

fn system_uses_dark_mode() -> bool {
    let mut value: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

/// Dark title bar in dark mode, and a caption color that blends into the sidebar.
fn apply_to_window(hwnd: HWND, palette: &Palette) {
    let caption = colorref(palette.strip);
    unsafe {
        let dark = BOOL::from(palette.dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const _ as *const _,
            size_of::<COLORREF>() as u32,
        );
    }
}

fn to_rect(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn from_rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

// A large DPI scale or a changed monitor layout can leave the toolbar (including
// every window control) off screen even when part of the window still intersects it.
fn fit_window(rect: Rect, work: Rect) -> Rect {
    let width = rect.right.saturating_sub(rect.left).min(work.width());
    let height = rect.bottom.saturating_sub(rect.top).min(work.height());
    if width <= 0 || height <= 0 {
        return rect;
    }
    let left = rect.left.clamp(work.left, work.right - width);
    let top = rect.top.clamp(work.top, work.bottom - height);
    Rect { left, top, right: left + width, bottom: top + height }
}

// ------------------------------------------------------------------ the window

struct FullscreenRestore {
    style: isize,
    placement: WINDOWPLACEMENT,
}

/// The main window, its panes and the command bar's popup.
pub struct Host {
    hwnd: HWND,
    env: Option<Env>,
    /// Holds the sidebar's webview.
    sidebar_pane: HWND,
    agent_pane: HWND,
    sidebar_toggle_pane: HWND,
    /// The page cards. Tab webviews live in the first, except the right-hand tab of a split,
    /// which lives in the second.
    panes: [HWND; 2],
    split_divider: frame::SplitDivider,
    /// Overlays that round the outside corners of the page area.
    page_corners: [HWND; 4],
    corner_style: RefCell<Option<(i32, Rgb, [Vec<u8>; 4])>>,
    page_resize_edge: HWND,
    resize_edge_style: Cell<Option<(i32, i32, Rgb)>>,
    dialog_backdrop: HWND,
    command_popup: HWND,
    /// The agent's dock: a small card over the page while the agent works with its panel
    /// closed. A popup like the command bar, for the same rounded corners and shadow.
    dock_popup: HWND,
    /// Set while in full screen: how to put the window back.
    fullscreen: Option<FullscreenRestore>,
}

impl Host {
    fn new(hwnd: HWND, palette: &Palette) -> Result<Host> {
        // Created bottom to top: the sidebar stacks above the page so it can slide over it,
        // and over the cards' corners, which stack above the cards.
        let content_pane = frame::create_pane(hwnd)?;
        // The right-hand card of split view; hidden until a split is shown.
        let split_pane = frame::create_pane(hwnd)?;
        unsafe {
            let _ = ShowWindow(split_pane, SW_HIDE);
        }
        let split_divider = frame::SplitDivider::new(hwnd, palette.split_divider)?;
        let mut page_corners = [HWND::default(); 4];
        for corner in &mut page_corners {
            *corner = frame::create_corner(hwnd)?;
        }
        let agent_pane = frame::create_pane(hwnd)?;
        let page_resize_edge = frame::create_corner(hwnd)?;
        let sidebar_pane = frame::create_pane(hwnd)?;
        let sidebar_toggle_pane = frame::create_pane(hwnd)?;
        let dialog_backdrop = frame::create_dialog_backdrop(hwnd)?;
        let command_popup = frame::create_popup(hwnd, palette.dark)?;
        let dock_popup = frame::create_popup(hwnd, palette.dark)?;
        Ok(Host {
            hwnd,
            env: None,
            sidebar_pane,
            agent_pane,
            sidebar_toggle_pane,
            panes: [content_pane, split_pane],
            split_divider,
            page_corners,
            corner_style: RefCell::new(None),
            page_resize_edge,
            resize_edge_style: Cell::new(None),
            dialog_backdrop,
            command_popup,
            dock_popup,
            fullscreen: None,
        })
    }

    pub fn set_env(&mut self, env: Env) {
        self.env = Some(env);
    }

    /// Profiles (16): WebView2 profiles need controller options (`ICoreWebView2Environment10`,
    /// in every current Evergreen runtime). One environment hosts them all; each profile has
    /// its own folder under the user-data folder, and a temporary (InPrivate) one keeps its data
    /// in memory, shared by its tabs.
    pub fn profile_support(&self) -> Support {
        let on = self.env.as_ref().is_some_and(|e| e.cast::<ICoreWebView2Environment10>().is_ok());
        Support { profiles: on, shared_temporary: true }
    }

    /// Start making a controller in `parent`, in profile `store`.
    fn start_controller(env: &Env, parent: HWND, store: &Store, handler: &ICoreWebView2CreateCoreWebView2ControllerCompletedHandler) -> Result<()> {
        let name = match store {
            Store::Main => return unsafe { env.CreateCoreWebView2Controller(parent, handler) },
            Store::Saved { name, .. } | Store::Temporary { name } => name,
        };
        unsafe {
            let env10 = env.cast::<ICoreWebView2Environment10>()?;
            let options = env10.CreateCoreWebView2ControllerOptions()?;
            options.SetProfileName(&HSTRING::from(name.as_str()))?;
            options.SetIsInPrivateModeEnabled(matches!(store, Store::Temporary { .. }))?;
            env10.CreateCoreWebView2ControllerWithOptions(parent, &options, handler)
        }
    }

    /// Run `f` with profile `store`'s `ICoreWebView2Profile`, from a hidden webview made in it
    /// for the purpose (closed by `f`'s `done`). Clearing or deleting a profile needs one, and
    /// the profile may have no tab open.
    fn with_profile(&self, store: &Store, f: impl FnOnce(ICoreWebView2Profile, Box<dyn FnOnce()>) + 'static) {
        let Some(env) = &self.env else { return };
        let Ok(host) = frame::create_tab_host(self.panes[0]) else { return };
        let f = std::cell::RefCell::new(Some(f));
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
            let controller = hr.and_then(|_| c.ok_or_else(|| Error::from(E_POINTER)));
            let profile = controller.as_ref().ok().and_then(|c| unsafe { c.CoreWebView2() }.ok()).and_then(|v| {
                v.cast::<ICoreWebView2_13>().and_then(|v13| unsafe { v13.Profile() }).ok()
            });
            let done: Box<dyn FnOnce()> = Box::new(move || unsafe {
                if let Ok(c) = &controller {
                    let _ = c.Close();
                }
                let _ = DestroyWindow(host);
            });
            match (profile, f.borrow_mut().take()) {
                (Some(profile), Some(f)) => f(profile, done),
                _ => {
                    browser::log("profiles: couldn't open the profile to clear or delete it");
                    done();
                }
            }
            Ok(())
        }));
        if Self::start_controller(env, host, store, &handler).is_err() {
            unsafe {
                let _ = DestroyWindow(host);
            }
        }
    }

    /// "Sign out of everything": clear a profile's cookies, storage and cache
    /// (`ICoreWebView2Profile2::ClearBrowsingDataAll`); `Event::ProfileCleared(id)` follows.
    pub fn clear_profile(&self, store: &Store, id: ProfileId) {
        self.with_profile(store, move |profile, done| {
            let cleared = profile.cast::<ICoreWebView2Profile2>().and_then(|p2| {
                let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |_| {
                    browser::post(Event::ProfileCleared(id));
                    Ok(())
                }));
                unsafe { p2.ClearBrowsingDataAll(&handler) }
            });
            if cleared.is_err() {
                browser::log("profiles: this WebView2 runtime can't clear a profile's data");
            }
            done();
        });
    }

    /// Delete a profile: its data is cleared, then the profile is marked for deletion
    /// (`ICoreWebView2Profile8::Delete`), which closes its webviews and removes its folder.
    pub fn delete_profile(&self, store: &Store) {
        self.with_profile(store, move |profile, done| {
            let Ok(p2) = profile.cast::<ICoreWebView2Profile2>() else {
                done();
                return;
            };
            let after = profile.clone();
            let done = std::cell::RefCell::new(Some(done));
            let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |_| {
                match after.cast::<ICoreWebView2Profile8>() {
                    // Delete closes the helper webview itself.
                    Ok(p8) => {
                        if unsafe { p8.Delete() }.is_err() {
                            browser::log("profiles: deleting the profile's folder failed");
                        }
                    }
                    Err(_) => browser::log("profiles: this WebView2 runtime can't delete a profile; its data was cleared"),
                }
                if let Some(done) = done.borrow_mut().take() {
                    done();
                }
                Ok(())
            }));
            if unsafe { p2.ClearBrowsingDataAll(&handler) }.is_err() {
                browser::log("profiles: clearing the profile before deleting it failed");
            }
        });
    }

    /// Start creating a webview in `parent` (a tab's own host window, if `tab_host`), in
    /// profile `store`; `make` turns the result into the event to post.
    fn create_view(&self, parent: HWND, tab_host: bool, store: &Store, make: impl FnOnce(Res<View>) -> Event + 'static) -> Res<()> {
        let host = tab_host.then(|| TabHost(parent));
        let Some(env) = &self.env else {
            return Err("WebView2 is not ready".into());
        };
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
            let view = match (hr, c) {
                (Ok(()), Some(controller)) => View::new(controller, host),
                (hr, controller) => {
                    if let Some(controller) = controller {
                        let _ = unsafe { controller.Close() };
                    }
                    Err(hr.err().unwrap_or_else(|| Error::from(E_POINTER)))
                }
            };
            browser::post(make(view.map_err(|e| e.to_string())));
            Ok(())
        }));
        Self::start_controller(env, parent, store, &handler).map_err(|e| e.to_string())
    }

    pub fn create_ui_view(&self, generation: u64, surface: Surface, _ui_dir: &str, _background: Rgb) -> Res<()> {
        let parent = match surface {
            Surface::Sidebar => self.sidebar_pane,
            Surface::SidebarToggle => self.sidebar_toggle_pane,
            Surface::CommandBar => self.command_popup,
            // Along the top of its card, beside (never over) the tab host windows.
            Surface::Toolbar(pane) => self.panes[pane],
            Surface::Agent => self.agent_pane,
            Surface::AgentDock => self.dock_popup,
        };
        self.create_view(parent, false, &Store::Main, move |view| Event::UiViewReady(generation, surface, view))
    }

    /// A tab's webview, in its profile (16).
    pub fn create_tab_view(&self, key: TabViewId, pane: usize, _ui_dir: &str, background: Rgb, store: &Store) -> Res<()> {
        let host = frame::create_tab_host(self.panes[pane]).map_err(|e| e.to_string())?;
        frame::set_pane_color(host, background);
        self.create_view(host, true, store, move |view| Event::TabViewReady(key, view))
    }

    /// Move a tab's webview (its host window) into card pane `pane`.
    pub fn move_to_pane(&self, view: &View, pane: usize) -> Res<()> {
        let Some(host) = view.host() else {
            return unsafe { view.controller.native.SetParentWindow(self.panes[pane]) }.map_err(|e| e.to_string());
        };
        unsafe {
            SetParent(host, Some(self.panes[pane])).map_err(|e| e.to_string())?;
            let _ = view.controller.native.NotifyParentWindowPositionChanged();
        }
        Ok(())
    }

    /// Device-independent pixels to physical pixels at the window's DPI.
    pub fn scale(&self, dip: i32) -> i32 {
        frame::scale(self.hwnd, dip)
    }

    pub fn client_rect(&self) -> Rect {
        let mut rc = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut rc) };
        from_rect(rc)
    }

    /// A repeating timer; `Browser::on_timer(id)` runs each time until it's killed.
    pub fn set_timer(&self, id: TimerId, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    pub fn kill_timer(&self, id: TimerId) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    pub fn close_window(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_title(&self, title: &str) {
        let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(title)) };
    }

    /// The window, for a system dialog that belongs to it (Windows Hello, spec 15).
    pub fn window_handle(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    pub fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    /// The user is in this window (it's the foreground window, or owns it, like the command bar).
    pub fn window_active(&self) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            !fg.is_invalid() && GetAncestor(fg, GA_ROOTOWNER) == self.hwnd
        }
    }

    /// A system notification for agent task `task` (a toast). True if its click will come back
    /// (`WorkerEvent::NotificationClicked`); false if the taskbar button flashed instead.
    pub fn notify(&self, title: &str, body: &str, task: u64) -> bool {
        notify::notify(self.hwnd, title, body, task)
    }

    /// Bring the window forward (a notification was clicked).
    pub fn bring_to_front(&self) {
        unsafe {
            // Started hidden at login (19): the window shows now.
            if !IsWindowVisible(self.hwnd).as_bool() {
                login::open(self.hwnd);
            }
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn foreground_launch(&self) {
        self.bring_to_front();
        unsafe {
            if GetForegroundWindow() != self.hwnd {
                let _ = FlashWindowEx(&FLASHWINFO {
                    cbSize: size_of::<FLASHWINFO>() as u32,
                    hwnd: self.hwnd,
                    dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                    uCount: 0,
                    dwTimeout: 0,
                });
            }
        }
    }

    /// The cursor, in client coordinates.
    pub fn cursor_pos(&self) -> (i32, i32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        (pt.x, pt.y)
    }

    pub fn left_button_down(&self) -> bool {
        primary_button_down()
    }

    /// Cover the whole monitor without a frame, or put the window back.
    pub fn set_fullscreen(&mut self, on: bool) {
        let hwnd = self.hwnd;
        unsafe {
            if on {
                if self.fullscreen.is_some() {
                    return;
                }
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                let mut placement = WINDOWPLACEMENT {
                    length: size_of::<WINDOWPLACEMENT>() as u32,
                    ..Default::default()
                };
                let _ = GetWindowPlacement(hwnd, &mut placement);
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(monitor, &mut info);
                self.fullscreen = Some(FullscreenRestore { style, placement });
                SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
                let m = info.rcMonitor;
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    m.left,
                    m.top,
                    m.right - m.left,
                    m.bottom - m.top,
                    SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            } else if let Some(restore) = self.fullscreen.take() {
                SetWindowLongPtrW(hwnd, GWL_STYLE, restore.style);
                let _ = SetWindowPlacement(hwnd, &restore.placement);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// The window's normal rect in WINDOWPLACEMENT coordinates, and whether it's maximized.
    pub fn placement(&self) -> (Rect, bool) {
        let placement = match &self.fullscreen {
            Some(restore) => restore.placement,
            None => {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = unsafe { GetWindowPlacement(self.hwnd, &mut p) };
                p
            }
        };
        let maximized =
            placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 || placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0;
        (from_rect(placement.rcNormalPosition), maximized)
    }

    /// Put the (still hidden) window where it was last time, if that's on a screen now.
    pub fn restore_placement(&self, r: Rect) -> bool {
        let monitor = unsafe { MonitorFromRect(&to_rect(r), MONITOR_DEFAULTTONULL) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if monitor.is_invalid() || !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return false;
        }
        // WINDOWPLACEMENT already excludes a taskbar on the top or left.
        let work = from_rect(info.rcWork);
        let (left, top) = (info.rcMonitor.left, info.rcMonitor.top);
        let area = Rect { left, top, right: left + work.width(), bottom: top + work.height() };
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: SW_HIDE.0 as u32,
            rcNormalPosition: to_rect(fit_window(r, area)),
            ..Default::default()
        };
        unsafe { SetWindowPlacement(self.hwnd, &placement) }.is_ok()
    }

    pub fn set_frame_scene(&self, mut strips: Vec<browser::frame_scene::Strip>) {
        for strip in &mut strips {
            // GDI reads top-down BGRA, while the shared rasterizer produces RGBA.
            for pixel in strip.rgba.chunks_exact_mut(4) { pixel.swap(0, 2); }
        }
        FRAME_SCENE.replace(strips);
        unsafe { let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true); }
    }

    /// The color card pane `pane` shows where its webview hasn't drawn yet.
    pub fn set_pane_color(&self, pane: usize, rgb: Rgb) {
        frame::set_pane_color(self.panes[pane], rgb);
    }

    /// Move the cards and browser chrome together. `split_change` shows or hides the second card.
    pub fn move_panes(&self, cards: [Rect; 2], split_change: Option<bool>, divider: Option<Rect>, chrome: ChromeLayout) {
        // Match the sidebar document while a widened pane waits for its next WebView2 frame.
        frame::set_pane_color(self.hwnd, chrome.color);
        frame::set_pane_color(self.agent_pane, chrome.color);
        frame::set_pane_color(self.sidebar_pane, chrome.color);
        let mut moves = vec![
            (self.panes[0], to_rect(cards[0]), Some(HWND_BOTTOM), None),
            (self.panes[1], to_rect(cards[1]), Some(HWND_BOTTOM), split_change),
        ];
        let handle = self.split_divider.hwnd;
        if let Some(hit) = divider.and_then(|line| self.split_divider.prepare_rect(line, self.hwnd)) {
            moves.push((handle, to_rect(hit), None, Some(true)));
        } else {
            unsafe {
                if GetCapture() == handle {
                    let _ = ReleaseCapture();
                }
                // Keep the cached surface size while the divider is hidden.
                let _ = ShowWindow(handle, SW_HIDE);
            }
        }
        if let Some(size) = chrome.page_corners.iter().map(|corner| corner.width()).find(|width| *width > 0) {
            let style = (size, chrome.color, chrome.corner_pixels);
            if self.corner_style.borrow().as_ref() != Some(&style) {
                for (index, hwnd) in self.page_corners.into_iter().enumerate() {
                    frame::paint_corner(hwnd, size, chrome.color, &style.2[index], index);
                }
                self.corner_style.replace(Some(style));
            }
        }
        for (hwnd, rect) in self.page_corners.into_iter().zip(chrome.page_corners) {
            let shown = rect.width() > 0;
            let size = self.corner_style.borrow().as_ref().map_or(0, |style| style.0);
            // Keep the layered bitmap at its current size while the corner is hidden.
            let place = if shown { rect } else { Rect { left: 0, top: 0, right: size, bottom: size } };
            moves.push((hwnd, to_rect(place), None, Some(shown)));
        }
        moves.push((self.agent_pane, to_rect(chrome.agent), None, None));
        moves.push((self.sidebar_pane, to_rect(chrome.sidebar), Some(self.sidebar_toggle_pane), None));
        moves.push((self.sidebar_toggle_pane, to_rect(chrome.toggle), Some(HWND_TOP), None));
        frame::move_panes(&moves);
    }

    pub fn move_split_divider(&self, line: Rect) {
        self.split_divider.move_to(line, self.hwnd);
    }

    pub fn move_sidebar_overlay(&self, rect: Rect) {
        unsafe {
            let _ = SetWindowPos(self.sidebar_pane, None, rect.left, rect.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// Cover the edge that WebView2 can leave white while replacing its resized surface.
    pub fn cover_page_resize_edge(&self, rect: Rect, color: Rgb) {
        let style = (rect.width(), rect.height(), color);
        if self.resize_edge_style.get() != Some(style) {
            if !frame::paint_solid(self.page_resize_edge, style.0, style.1, color) {
                return;
            }
            self.resize_edge_style.set(Some(style));
        }
        unsafe {
            let _ = SetWindowPos(self.page_resize_edge, Some(HWND_TOP), rect.left, rect.top, 0, 0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    pub fn uncover_page_resize_edge(&self) {
        unsafe { let _ = ShowWindow(self.page_resize_edge, SW_HIDE); }
    }

    /// A one-shot timer paces frames without blocking the message loop.
    pub fn request_animate(&self) {
        schedule_animation(self.hwnd);
    }

    /// Put the command bar's window at `r` (client coordinates), or off screen while it's
    /// closed (cloaked, still rendering).
    pub fn place_command_bar(&self, r: Rect, shown: bool, dialog: bool) {
        unsafe {
            if dialog && shown {
                let rc = self.client_rect();
                let _ = SetWindowPos(self.dialog_backdrop, Some(HWND_TOP), 0, 0, rc.width(), rc.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else if IsWindowVisible(self.dialog_backdrop).as_bool() {
                let _ = ShowWindow(self.dialog_backdrop, SW_HIDE);
            }
        }
        let mut origin = POINT { x: r.left, y: r.top };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        if !shown {
            origin = POINT { x: -20000, y: -20000 };
        }
        unsafe {
            let _ = SetWindowPos(
                self.command_popup,
                None,
                origin.x,
                origin.y,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    pub fn show_command_window(&self) {
        if !self.window_active() || !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            // The asynchronous "present" may arrive after Alt+Tab, or during
            // a hidden launch. A never-activated popup gets no WM_ACTIVATE loss.
            browser::post(Event::CommandBarDeactivated);
            return;
        }
        frame::set_cloaked(self.command_popup, false);
        unsafe {
            // Only take the foreground if we already have it (never steal it from another app).
            if GetForegroundWindow() == self.hwnd {
                let _ = SetForegroundWindow(self.command_popup);
            }
        }
    }

    pub fn hide_command_window(&self) {
        frame::set_cloaked(self.command_popup, true);
    }

    /// After the command bar is hidden: give activation back to the main window.
    pub fn command_window_hidden(&self) {
        unsafe {
            if GetForegroundWindow() == self.command_popup {
                let _ = SetForegroundWindow(self.hwnd);
            } else if GetActiveWindow() == self.command_popup {
                let _ = SetActiveWindow(self.hwnd);
            }
        }
    }

    /// The command bar's window is the active one.
    pub fn command_bar_active(&self) -> bool {
        unsafe { GetActiveWindow() == self.command_popup }
    }

    /// Put the agent's dock at `r` (client coordinates), or out of sight (cloaked, still
    /// rendering).
    pub fn place_dock(&self, r: Rect, shown: bool) {
        let mut origin = POINT { x: r.left, y: r.top };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        if !shown {
            origin = POINT { x: -20000, y: -20000 };
        }
        frame::set_cloaked(self.dock_popup, !shown);
        unsafe {
            let _ = SetWindowPos(
                self.dock_popup,
                None,
                origin.x,
                origin.y,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// A click in the dock activated it: give activation back to the browser window.
    pub fn dock_used(&self) {
        unsafe {
            if GetForegroundWindow() == self.dock_popup {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }
}

// ------------------------------------------------------------------ webviews

struct TabHost(HWND);

impl Drop for TabHost {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Controller {
    native: ICoreWebView2Controller,
    host: RefCell<Option<TabHost>>,
    closed: Cell<bool>,
}

impl Controller {
    fn close(&self) {
        if !self.closed.replace(true) {
            let _ = unsafe { self.native.Close() };
            self.host.borrow_mut().take();
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.close();
    }
}

/// Suppresses the default native window and keeps the engine's request pending until the
/// browser has created an un-navigated view in the opener's profile.
pub struct PopupRequest {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl PopupRequest {
    pub fn attach(self, view: &View) -> Res<()> {
        unsafe { self.args.SetNewWindow(&view.view) }.map_err(|e| e.to_string())
    }
}

impl Drop for PopupRequest {
    fn drop(&mut self) {
        let _ = unsafe { self.deferral.Complete() };
    }
}

/// One WebView2 webview.
#[derive(Clone)]
pub struct View {
    controller: Rc<Controller>,
    resources: Rc<resources::Resources>,
    view: ICoreWebView2,
}

impl View {
    fn new(native: ICoreWebView2Controller, host: Option<TabHost>) -> Result<View> {
        let controller = Rc::new(Controller { native, host: RefCell::new(host), closed: Cell::new(false) });
        let view = unsafe { controller.native.CoreWebView2()? };
        Ok(View { controller, view, resources: Rc::default() })
    }

    fn host(&self) -> Option<HWND> {
        self.controller.host.borrow().as_ref().map(|host| host.0)
    }

    /// Settings and events for the sidebar, a card's toolbar or the command bar.
    pub fn configure_ui(&self, generation: u64, surface: Surface, ui_dir: &str, background: Rgb) -> Res<()> {
        self.configure_ui_inner(generation, surface, ui_dir, background).map_err(|e| e.to_string())
    }

    fn configure_ui_inner(&self, generation: u64, surface: Surface, ui_dir: &str, background: Rgb) -> Result<()> {
        let (controller, view) = (&self.controller.native, &self.view);
        let post = move |event| browser::post(Event::FromUiView(generation, Box::new(event)));
        unsafe {
            let settings = view.Settings()?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            if surface.is_window_chrome() && let Ok(settings) = settings.cast::<ICoreWebView2Settings5>() {
                settings.SetIsPinchZoomEnabled(false)?;
            }
            if surface == Surface::Sidebar && let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
                settings.SetIsSwipeNavigationEnabled(false)?;
            }
            // The sidebar and toolbars send dragWindow to the host. WebView2's own drag
            // regions can hang the UI thread while repositioning their child windows.
            if !cfg!(debug_assertions) {
                settings.SetAreDefaultContextMenusEnabled(false)?;
                settings.SetAreDevToolsEnabled(false)?;
            }
            set_background(controller, background);

            view.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(UI_HOST),
                &HSTRING::from(ui_dir),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
            )?;

            let mut token = 0i64;
            view.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut source = PWSTR::null();
                        args.Source(&mut source)?;
                        if !take_pwstr(source).starts_with(surface.url()) {
                            return Ok(());
                        }
                        let mut msg = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut msg).is_ok() {
                            post(Event::UiMessage(surface, take_pwstr(msg)));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            // The UI webview must only ever show our own pages; anything else opens as a tab.
            view.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        let uri = take_pwstr(uri);
                        if !uri.starts_with(UI_ORIGIN) {
                            args.SetCancel(true)?;
                            post(Event::OpenInNewTab(uri));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            view.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        args.SetHandled(true)?;
                        post(Event::OpenInNewTab(take_pwstr(uri)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            view.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                        args.ProcessFailedKind(&mut kind)?;
                        if renderer_failed(kind) {
                            post(Event::UiRendererExited(surface));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            register_accelerators(controller)?;
        }
        Ok(())
    }

    /// Settings and events for a tab's webview.
    pub fn configure_tab(&self, key: TabViewId, ui_dir: &str) -> Res<()> {
        self.resources.navigation.bind(key);
        self.configure_tab_inner(key, ui_dir).map_err(|e| e.to_string())
    }

    fn configure_tab_inner(&self, key: TabViewId, ui_dir: &str) -> Result<()> {
        let id = key.tab;
        let (controller, view) = (&self.controller.native, &self.view);
        unsafe {
            // Lets the built-in new tab page load; DENY_CORS keeps web pages from reading it.
            view.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(UI_HOST),
                &HSTRING::from(ui_dir),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
            )?;
            if let Ok(s4) = view.Settings()?.cast::<ICoreWebView2Settings4>() {
                // Offer to save passwords and fill in forms, like other browsers.
                let _ = s4.SetIsPasswordAutosaveEnabled(true);
                let _ = s4.SetIsGeneralAutofillEnabled(true);
            }
            register_tab_events(key, view)?;
            files::register_downloads(id, view)?;
            register_accelerators(controller)?;
            let mut token = 0i64;
            controller.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    key.post(Event::TabFocused(id));
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    pub fn navigate(&self, url: &str) -> Res<()> {
        if self.resources.navigation.defer(url) { return Ok(()); }
        unsafe { self.view.Navigate(&HSTRING::from(url)) }.map_err(|e| e.to_string())
    }

    pub fn page_zoom(&self) -> f64 {
        let mut zoom = 1.0;
        let _ = unsafe { self.controller.native.ZoomFactor(&mut zoom) };
        zoom
    }

    pub fn set_page_zoom(&self, zoom: f64) {
        let _ = unsafe { self.controller.native.SetZoomFactor(zoom) };
    }

    pub fn reload(&self) {
        let _ = self.try_reload();
    }

    pub fn take_navigation_abort(&self) -> bool {
        self.resources.navigation.take_abort()
    }

    pub fn try_reload(&self) -> Res<()> {
        if self.resources.navigation.reload_pending() { return Ok(()); }
        unsafe { self.view.Reload() }.map_err(|e| e.to_string())
    }

    pub fn stop(&self) {
        self.resources.navigation.cancel();
        let _ = unsafe { self.view.Stop() };
    }

    pub fn back(&self) {
        self.resources.navigation.supersede();
        let _ = unsafe { self.view.GoBack() };
    }

    pub fn forward(&self) {
        self.resources.navigation.supersede();
        let _ = unsafe { self.view.GoForward() };
    }

    /// Bounds relative to the webview's pane (or popup).
    pub fn set_bounds(&self, r: Rect) {
        let Some(host) = self.host() else {
            let _ = unsafe { self.controller.native.SetBounds(to_rect(r)) };
            return;
        };
        let (w, h) = (r.width().max(0), r.height().max(0));
        unsafe {
            let mut client = RECT::default();
            let resize = if GetClientRect(host, &mut client).is_ok() && client.right == w && client.bottom == h {
                SWP_NOSIZE
            } else {
                // Start the renderer resize before exposing any newly revealed part of the host.
                let _ = self.controller.native.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h });
                SWP_NOCOPYBITS
            };
            let _ = SetWindowPos(
                host, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | resize,
            );
        }
    }

    /// Hidden webviews stop rendering; showing a suspended one resumes it. A tab's host
    /// window shows and hides with it, at once (WebView2 does its part a moment later).
    pub fn set_visible(&self, visible: bool) {
        unsafe {
            if visible {
                let _ = self.controller.native.SetIsVisible(true);
            }
            if let Some(host) = self.host() {
                // Keep the incoming tab underneath the outgoing one until it has drawn.
                let visibility = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
                let _ = SetWindowPos(host, None, 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | visibility);
            }
            if !visible {
                let _ = self.controller.native.SetIsVisible(false);
            }
        }
    }

    /// Put a tab underneath the other tabs in its pane, so one still on screen stays on top.
    pub fn send_to_back(&self) {
        if let Some(host) = self.host() {
            unsafe {
                let _ = SetWindowPos(
                    host,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }

    pub fn set_background(&self, rgb: Rgb) {
        set_background(&self.controller.native, rgb);
        if let Some(host) = self.host() {
            frame::set_pane_color(host, rgb);
        }
    }

    pub fn focus(&self) {
        // A controller can finish opening after the window was minimized, the
        // command bar took focus, or the user switched to another application.
        unsafe {
            let mut parent = HWND::default();
            if self.controller.native.ParentWindow(&mut parent).is_err() || !IsWindowVisible(parent).as_bool() {
                return;
            }
            let root = GetAncestor(parent, GA_ROOT);
            if !root.is_invalid() && root == GetForegroundWindow() && !IsIconic(root).as_bool() {
                let _ = self.controller.native.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    pub fn close(&self) {
        self.controller.close();
    }

    /// The page receives it as a `message` event whose `data` is the parsed JSON.
    pub fn post_json(&self, json: &str) {
        let _ = unsafe { self.view.PostWebMessageAsJson(&HSTRING::from(json)) };
    }

    pub fn eval(&self, js: &str) {
        let _ = unsafe { self.view.ExecuteScript(&HSTRING::from(js), None) };
    }

    /// Run a script and post `event(id, result)`, the result as JSON.
    pub fn eval_with_result(&self, js: &str, id: TabId, event: impl Fn(TabId, String) -> Event + 'static) {
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |hr, result| {
            if hr.is_ok() {
                browser::post(event(id, result));
            }
            Ok(())
        }));
        let _ = unsafe { self.view.ExecuteScript(&HSTRING::from(js), &handler) };
    }

    /// Run a script for the agent; `Event::Script(req, …)` follows with its result as JSON, or
    /// an error. (WebView2 doesn't wait for promises; the scripts return plain values.)
    pub fn eval_request(&self, js: &str, req: u64) {
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |hr, result| {
            browser::post(Event::Script(req, hr.map(|_| result).map_err(|e| e.message())));
            Ok(())
        }));
        if let Err(e) = unsafe { self.view.ExecuteScript(&HSTRING::from(js), &handler) } {
            browser::post(Event::Script(req, Err(e.message())));
        }
    }

    /// Call a DevTools protocol method (real, trusted input: `Input.dispatchMouseEvent`,
    /// `Input.insertText`; screenshots: `Page.captureScreenshot`). `Event::Script(req, …)`
    /// follows. Returns false if this engine can't (macOS).
    pub fn cdp(&self, method: &str, params: &str, req: u64) -> bool {
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, result| {
            browser::post(Event::Script(req, hr.map(|_| result).map_err(|e| e.message())));
            Ok(())
        }));
        if let Err(e) = unsafe { self.view.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &handler) } {
            browser::post(Event::Script(req, Err(e.message())));
        }
        true
    }

    /// Unfreeze a suspended page without showing it.
    pub fn resume(&self) {
        if let Ok(v3) = self.view.cast::<ICoreWebView2_3>() {
            let _ = unsafe { v3.Resume() };
        }
    }

    pub fn state(&self) -> PageState {
        let view = &self.view;
        let mut state = PageState::default();
        unsafe {
            let mut s = PWSTR::null();
            if view.Source(&mut s).is_ok() {
                state.url = Some(take_pwstr(s));
            }
            let mut s = PWSTR::null();
            if view.DocumentTitle(&mut s).is_ok() {
                state.title = Some(take_pwstr(s));
            }
            let mut b = BOOL::default();
            if view.CanGoBack(&mut b).is_ok() {
                state.can_back = Some(b.as_bool());
            }
            let mut b = BOOL::default();
            if view.CanGoForward(&mut b).is_ok() {
                state.can_forward = Some(b.as_bool());
            }
            if let Ok(v8) = view.cast::<ICoreWebView2_8>() {
                let mut b = BOOL::default();
                if v8.IsDocumentPlayingAudio(&mut b).is_ok() {
                    state.audible = Some(b.as_bool());
                }
                let mut b = BOOL::default();
                if v8.IsMuted(&mut b).is_ok() {
                    state.muted = Some(b.as_bool());
                }
            }
            if let Ok(v15) = view.cast::<ICoreWebView2_15>() {
                let mut s = PWSTR::null();
                if v15.FaviconUri(&mut s).is_ok() {
                    state.favicon = Some(take_pwstr(s));
                }
            }
        }
        state
    }

    pub fn toggle_mute(&self) {
        if let Ok(v8) = self.view.cast::<ICoreWebView2_8>() {
            let mut muted = BOOL::default();
            unsafe {
                if v8.IsMuted(&mut muted).is_ok() {
                    let _ = v8.SetIsMuted(!muted.as_bool());
                }
            }
        }
    }

    /// Background tabs ask WebView2 to keep memory low; the visible tab gets normal limits.
    pub fn set_memory_target(&self, visible: bool) {
        if let Ok(v19) = self.view.cast::<ICoreWebView2_19>() {
            let level = if visible {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            };
            let _ = unsafe { v19.SetMemoryUsageTargetLevel(level) };
        }
    }

    /// Freeze the page; `Event::TabSuspended` follows. False if it couldn't be asked.
    pub fn try_suspend(&self, key: TabViewId) -> bool {
        let Ok(v3) = self.view.cast::<ICoreWebView2_3>() else { return false };
        let handler = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
            key.post(Event::TabSuspended(key.tab, hr.is_ok() && ok));
            Ok(())
        }));
        unsafe { v3.TrySuspend(&handler) }.is_ok()
    }

    pub fn exit_fullscreen(&self) {
        if self.contains_fullscreen() == Some(true) {
            self.eval("if (document.fullscreenElement) document.exitFullscreen().catch(() => {});");
        }
    }

    pub fn contains_fullscreen(&self) -> Option<bool> {
        let mut b = BOOL::default();
        unsafe { self.view.ContainsFullScreenElement(&mut b) }.ok().map(|_| b.as_bool())
    }

    /// Keeps dropdowns, tooltips and IME windows positioned correctly.
    pub fn notify_parent_moved(&self) {
        let _ = unsafe { self.controller.native.NotifyParentWindowPositionChanged() };
    }
}

fn set_background(controller: &ICoreWebView2Controller, (r, g, b): Rgb) {
    if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
        let _ = unsafe { c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b }) };
    }
}

fn renderer_failed(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> bool {
    kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
}

unsafe fn register_tab_events(key: TabViewId, view: &ICoreWebView2) -> Result<()> {
    let id = key.tab;
    let mut token = 0i64;
    unsafe {
        view.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |_, _| {
                key.post(Event::TabUpdated(id));
                Ok(())
            })),
            &mut token,
        )?;
        view.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |_, _| {
                key.post(Event::TabUpdated(id));
                Ok(())
            })),
            &mut token,
        )?;
        view.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                key.post(Event::TabUpdated(id));
                Ok(())
            })),
            &mut token,
        )?;
        // A replacement navigation can start before the old document finishes.
        // Neither of the old callbacks may release a pending agent read.
        let navigation = Rc::new(Cell::new(0u64));
        let starting = navigation.clone();
        view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let mut uri = String::new();
                if let Some(args) = args {
                    let mut nav = 0;
                    let _ = args.NavigationId(&mut nav);
                    starting.set(nav);
                    let mut s = PWSTR::null();
                    if args.Uri(&mut s).is_ok() {
                        uri = take_pwstr(s);
                    }
                }
                key.post(Event::TabNavigating(id, uri));
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(v2) = view.cast::<ICoreWebView2_2>() {
            let ready = navigation.clone();
            let _ = v2.add_DOMContentLoaded(
                &DOMContentLoadedEventHandler::create(Box::new(move |_, args| {
                    let mut nav = 0;
                    if args.is_some_and(|a| a.NavigationId(&mut nav).is_ok()) && nav == ready.get() {
                        key.post(Event::TabDocumentReady(id));
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
        view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut nav = 0;
                if args.is_some_and(|a| a.NavigationId(&mut nav).is_ok()) && navigation.get() != 0 && nav != navigation.get() {
                    return Ok(());
                }
                key.post(Event::TabLoaded(id));
                Ok(())
            })),
            &mut token,
        )?;
        // Let WebView2 preserve the native WindowProxy, named targets and noopener policy.
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    args.SetHandled(true)?;
                    args.Uri(&mut uri)?;
                    let mut uri = take_pwstr(uri);
                    if uri.is_empty() {
                        uri = "about:blank".into();
                    }
                    let deferral = args.GetDeferral()?;
                    browser::post(Event::PopupRequested(key, uri, PopupRequest { args, deferral }));
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                key.post(Event::TabCloseRequested(id));
                Ok(())
            })),
            &mut token,
        )?;
        // Our own frame signal, the agent page script's "the user clicked or typed here", the
        // selection pill's page script (untrusted, like anything a page posts), and the new tab
        // page's "ask" and "go"; anything else is ignored.
        view.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut msg = PWSTR::null();
                    let text = args.TryGetWebMessageAsString(&mut msg).is_ok().then(|| take_pwstr(msg));
                    if let Some(m) = text.as_ref().filter(|m| m.starts_with(FRAME_MESSAGE) && m.len() < 40) {
                        key.post(Event::TabFramed(m.clone()));
                        return Ok(());
                    }
                    if text.as_deref() == Some(USER_INPUT_MESSAGE) {
                        key.post(Event::TabUserInput(id));
                        return Ok(());
                    }
                    if let Some(rest) = text.as_ref().and_then(|m| m.strip_prefix(ENTRY_MESSAGE)).filter(|r| r.len() <= MAX_ENTRY_MESSAGE) {
                        key.post(Event::PageEntry(id, rest.to_string()));
                        return Ok(());
                    }
                    let mut source = PWSTR::null();
                    args.Source(&mut source)?;
                    let source = take_pwstr(source);
                    if matches!(source.as_str(), NEW_TAB_URL | SETTINGS_URL | LIBRARY_URL) {
                        let msg = match text {
                            Some(t) => t,
                            None => {
                                let mut json = PWSTR::null();
                                args.WebMessageAsJson(&mut json)?;
                                take_pwstr(json)
                            }
                        };
                        let event = match source.as_str() {
                            SETTINGS_URL => Event::SettingsMessage(id, msg),
                            LIBRARY_URL => Event::LibraryMessage(id, msg),
                            _ => Event::NewTabMessage(id, msg),
                        };
                        key.post(event);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        add_ask_to_context_menu(id, view)?;
        view.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |_, _| {
                key.post(Event::TabFullscreenChanged(id));
                Ok(())
            })),
            &mut token,
        )?;
        view.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ProcessFailedKind(&mut kind)?;
                    if renderer_failed(kind) {
                        key.post(Event::TabCrashed(id));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(v8) = view.cast::<ICoreWebView2_8>() {
            v8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |_, _| {
                    key.post(Event::TabUpdated(id));
                    Ok(())
                })),
                &mut token,
            )?;
            v8.add_IsMutedChanged(
                &IsMutedChangedEventHandler::create(Box::new(move |_, _| {
                    key.post(Event::TabUpdated(id));
                    Ok(())
                })),
                &mut token,
            )?;
        }
        if let Ok(v15) = view.cast::<ICoreWebView2_15>() {
            v15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |_, _| {
                    key.post(Event::TabUpdated(id));
                    Ok(())
                })),
                &mut token,
            )?;
        }
    }
    Ok(())
}

/// "Ask the agent about this" at the top of a web page's context menu, on the selection, the
/// link or the image under the pointer, or the page. What it's about comes from WebView2's own
/// event, not from the page.
unsafe fn add_ask_to_context_menu(id: TabId, view: &ICoreWebView2) -> Result<()> {
    let (Ok(v11), Ok(env)) = (
        view.cast::<ICoreWebView2_11>(),
        view.cast::<ICoreWebView2_2>().and_then(|v| unsafe { v.Environment() }).and_then(|e| e.cast::<ICoreWebView2Environment9>()),
    ) else {
        return Ok(()); // an older runtime: no menu item
    };
    let mut token = 0i64;
    unsafe {
        v11.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                let mut source = PWSTR::null();
                sender.Source(&mut source)?;
                let source = take_pwstr(source);
                if !(source.starts_with("https://") || source.starts_with("http://")) || source.starts_with(UI_ORIGIN) {
                    return Ok(());
                }
                let what = context_target(&args.ContextMenuTarget()?)?;
                let item = env.CreateContextMenuItem(w!("Ask the agent about this"), None::<&IStream>, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND)?;
                let mut t = 0i64;
                item.add_CustomItemSelected(
                    &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                        browser::post(Event::ContextAsk(id, what.clone()));
                        Ok(())
                    })),
                    &mut t,
                )?;
                let separator = env.CreateContextMenuItem(w!(""), None::<&IStream>, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR)?;
                let items = args.MenuItems()?;
                items.InsertValueAtIndex(0, &separator)?;
                items.InsertValueAtIndex(0, &item)?;
                Ok(())
            })),
            &mut token,
        )
    }
}

/// What the context menu was opened on: {kind: "selection", text} | {kind: "link", url, text}
/// | {kind: "image", src, alt} | {kind: "page"}.
fn context_target(t: &ICoreWebView2ContextMenuTarget) -> Result<serde_json::Value> {
    use serde_json::json;
    let text = |get: unsafe fn(&ICoreWebView2ContextMenuTarget, *mut PWSTR) -> Result<()>| -> Result<String> {
        let mut s = PWSTR::null();
        unsafe { get(t, &mut s) }?;
        Ok(take_pwstr(s))
    };
    let has = |get: unsafe fn(&ICoreWebView2ContextMenuTarget, *mut BOOL) -> Result<()>| -> Result<bool> {
        let mut b = BOOL::default();
        unsafe { get(t, &mut b) }?;
        Ok(b.as_bool())
    };
    if has(ICoreWebView2ContextMenuTarget::HasSelection)? {
        return Ok(json!({ "kind": "selection", "text": text(ICoreWebView2ContextMenuTarget::SelectionText)? }));
    }
    if has(ICoreWebView2ContextMenuTarget::HasLinkUri)? {
        return Ok(json!({ "kind": "link", "url": text(ICoreWebView2ContextMenuTarget::LinkUri)?, "text": text(ICoreWebView2ContextMenuTarget::LinkText)? }));
    }
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
    unsafe { t.Kind(&mut kind) }?;
    if kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE && has(ICoreWebView2ContextMenuTarget::HasSourceUri)? {
        return Ok(json!({ "kind": "image", "src": text(ICoreWebView2ContextMenuTarget::SourceUri)?, "alt": "" }));
    }
    Ok(json!({ "kind": "page" }))
}

/// Browser keyboard shortcuts, active whether focus is in a page or in the UI.
unsafe fn register_accelerators(controller: &ICoreWebView2Controller) -> Result<()> {
    let mut token = 0i64;
    unsafe {
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                let up = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_UP || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_UP;
                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;
                let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                args.PhysicalKeyStatus(&mut status)?;
                if let Some((input, handled)) = voice_for_key(VIRTUAL_KEY(vk as u16), down, up, status.WasKeyDown.as_bool()) {
                    if handled {
                        args.SetHandled(true)?;
                    }
                    if let Some(input) = input {
                        browser::post(Event::Voice(input));
                    }
                    if handled {
                        return Ok(());
                    }
                }
                if !down {
                    return Ok(());
                }
                if let Some(cmd) = command_for_key(VIRTUAL_KEY(vk as u16)) {
                    args.SetHandled(true)?;
                    browser::post(Event::Command(cmd));
                }
                Ok(())
            })),
            &mut token,
        )
    }
}

/// Hold-to-talk: Ctrl+Space down (not its auto-repeat) and up (Space or Ctrl let go), Esc
/// while dictating, and any key while an answer is read aloud. Returns what to tell the
/// browser, and whether the key is used up (the page doesn't get it).
fn voice_for_key(vk: VIRTUAL_KEY, down: bool, up: bool, repeat: bool) -> Option<(Option<VoiceInput>, bool)> {
    let held = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let (ctrl, shift, alt) = (held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU));
    if down && vk == VK_SPACE && ctrl && !shift && !alt {
        if repeat {
            return Some((None, true));
        }
        TALK_KEY.set(true);
        return Some((Some(VoiceInput::Key(true)), true));
    }
    if up && TALK_KEY.get() && [VK_SPACE, VK_CONTROL, VK_LCONTROL, VK_RCONTROL].contains(&vk) {
        TALK_KEY.set(false);
        return Some((Some(VoiceInput::Key(false)), vk == VK_SPACE));
    }
    if down && vk == VK_ESCAPE && !ctrl && !shift && !alt && voice::claims_escape() {
        return Some((Some(VoiceInput::Escape), true));
    }
    let modifier = [VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_MENU, VK_LMENU, VK_RMENU].contains(&vk);
    if down && !modifier && voice::speaking() {
        // Stops the reading; the key still does what it does.
        voice::set_speaking(false);
        return Some((Some(VoiceInput::StopSpeaking), false));
    }
    None
}

pub fn copy_text(text: &str) -> Result<()> {
    use windows::ApplicationModel::DataTransfer::{Clipboard, DataPackage};
    let data = DataPackage::new()?;
    data.SetText(&HSTRING::from(text))?;
    Clipboard::SetContent(&data)?;
    Clipboard::Flush()
}

fn command_for_key(vk: VIRTUAL_KEY) -> Option<Command> {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    shortcut(vk, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU))
}

fn shortcut(vk: VIRTUAL_KEY, ctrl: bool, shift: bool, alt: bool) -> Option<Command> {
    use Command::*;
    Some(match (ctrl, shift, alt, vk) {
        (true, false, false, VK_T | VK_K) => NewTab,
        (true, true, false, VK_T) => ReopenClosedTab,
        (true, true, false, VK_C) => CopyTabUrl,
        (true, false, false, VK_W) | (true, false, false, VK_F4) => CloseTab,
        (true, false, false, VK_L) | (false, false, true, VK_D) | (false, false, false, VK_F6) => EditAddress,
        (true, false, false, VK_TAB) | (true, false, false, VK_NEXT) => NextTab,
        (true, true, false, VK_TAB) | (true, false, false, VK_PRIOR) => PrevTab,
        (true, false, false, VK_R) | (false, false, false, VK_F5) => Reload,
        (false, false, true, VK_LEFT) => Back,
        (false, false, true, VK_RIGHT) => Forward,
        (true, false, false, VK_S) => ToggleSidebar,
        (true, false, false, VK_J) => ToggleAgent,
        (true, true, false, VK_J) => AskSelection,
        // Esc stops the agent only while it's working; otherwise it's the page's.
        (false, false, false, VK_ESCAPE) if browser::agent_busy() => StopAgent,
        (false, false, false, VK_F11) => ToggleFullscreen,
        (true, false, false, VK_D) => ToggleBookmark,
        // The key left of Enter on US keyboards (backslash).
        (true, false, false, VK_OEM_5) => ToggleSplit,
        (true, false, false, VK_OEM_COMMA) => Settings,
        (true, _, false, VK_OEM_PLUS | VK_ADD) => ZoomIn,
        (true, false, false, VK_OEM_MINUS | VK_SUBTRACT) => ZoomOut,
        (true, false, false, k) if k.0 == 0x30 || k == VK_NUMPAD0 => ResetZoom,
        (true, false, false, k) if (0x31..=0x38).contains(&k.0) => SelectTab((k.0 - 0x31) as usize),
        (true, false, false, k) if k.0 == 0x39 => SelectTab(usize::MAX),
        (false, false, true, k) if (0x31..=0x39).contains(&k.0) => SelectSpace((k.0 - 0x31) as usize),
        _ => return None,
    })
}

#[test]
fn callback_bursts_share_a_wake_and_a_failed_post_can_retry() {
    let pending = AtomicBool::new(false);
    post_once(&pending, || false);
    assert!(!pending.load(Ordering::Acquire));
    let mut posts = 0;
    for _ in 0..2 {
        for _ in 0..100 {
            post_once(&pending, || {
                posts += 1;
                true
            });
        }
        assert!(pending.swap(false, Ordering::AcqRel));
    }
    assert_eq!(posts, 2);
}

#[test]
fn window_controls_fit_on_small_or_rearranged_monitors() {
    let work = Rect { left: -1366, top: 40, right: 0, bottom: 768 };
    let scaled = Rect { left: -1300, top: 80, right: 620, bottom: 1310 };
    assert_eq!(fit_window(scaled, work), work);
    let cropped = Rect { left: -600, top: -200, right: 400, bottom: 500 };
    let fitted = Rect { left: -1000, top: 40, right: 0, bottom: 740 };
    assert_eq!(fit_window(cropped, work), fitted);
    assert_eq!(fit_window(fitted, work), fitted);
}

#[test]
fn recover_stuck_ui_renderers_without_reloading_for_subframe_failures() {
    assert!(renderer_failed(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED));
    assert!(renderer_failed(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE));
    assert!(!renderer_failed(COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED));
    assert!(!renderer_failed(COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED));
}

#[test]
fn copy_address_leaves_normal_copy_to_the_page() {
    assert!(matches!(shortcut(VK_C, true, true, false), Some(Command::CopyTabUrl)));
    assert!(shortcut(VK_C, true, false, false).is_none());
    assert!(shortcut(VK_C, true, true, true).is_none());
}
