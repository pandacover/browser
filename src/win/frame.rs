//! Custom window frame. The window keeps its native resize borders, snapping, shadow and
//! rounded corners, but has no title bar: the toolbar or agent sidebar draws the window buttons, and the
//! page sits as a rounded card inside a thin margin.
//!
//! Also the child "panes" that hold webviews, the small windows that round the cards'
//! corners, and the command bar's popup window.

use std::cell::Cell;

use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{
                DWMWA_CLOAK, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmSetWindowAttribute,
            },
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint,
                CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint,
                FillRect, GetDC, HBRUSH, MapWindowPoints, PAINTSTRUCT, ReleaseDC, SelectObject,
            },
        },
        UI::{HiDpi::*, Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture}, WindowsAndMessaging::*},
    },
    core::*,
};

use super::TOP_RESIZE_DIP;
use crate::{
    browser::{self, CARD_MARGIN_DIP, Event, Rect, SPLIT_DIVIDER_HIT_DIP, SplitResize, split_hit_rect},
    theme::Rgb,
};

const PANE_CLASS: PCWSTR = w!("BrowserPane");
const DIVIDER_CLASS: PCWSTR = w!("BrowserSplitDivider");
const POPUP_CLASS: PCWSTR = w!("BrowserPopup");
const DIVIDER_TIMER: usize = 1;
const DIVIDER_FRAME_MS: u32 = 16;

thread_local! {
    // The browser has one divider. A low-priority timer delivers the latest sample at most once
    // per interval, leaving the message pump free to process input and paint.
    static DIVIDER_POINTER: Cell<Option<i32>> = const { Cell::new(None) };
}

pub fn scale(hwnd: HWND, dip: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    dip * dpi / 96
}

/// Panes are plain child windows that hold webviews. They let us control stacking order
/// (the sidebar can float over the page) and clip the page to rounded corners.
pub fn register_classes(instance: HINSTANCE, background: HBRUSH, popup_proc: WNDPROC) -> Result<()> {
    let pane = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(pane_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: background,
        lpszClassName: PANE_CLASS,
        ..Default::default()
    };
    let popup = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: popup_proc,
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: background,
        lpszClassName: POPUP_CLASS,
        ..Default::default()
    };
    let divider = WNDCLASSEXW {
        lpszClassName: DIVIDER_CLASS,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(divider_proc),
        hCursor: unsafe { LoadCursorW(None, IDC_SIZEWE)? },
        hbrBackground: HBRUSH::default(),
        ..pane
    };
    for class in [&pane, &popup, &divider] {
        if unsafe { RegisterClassExW(class) } == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

/// The resize handle is a cached layered surface above the cards. Moving it leaves the
/// WebView2 surfaces under it at their current size and leaves no GDI divider pixels to copy.
pub struct SplitDivider {
    pub hwnd: HWND,
    color: Rgb,
    /// Width and height of the surface, and width of the opaque line inside it.
    size: Cell<Option<(i32, i32, i32)>>,
}

impl SplitDivider {
    pub fn new(parent: HWND, color: Rgb) -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED, DIVIDER_CLASS, w!("Resize split panes"), WS_CHILD | WS_CLIPSIBLINGS,
                0, 0, 0, 0, Some(parent), None, None, None,
            )?
        };
        Ok(Self { hwnd, color, size: Cell::new(None) })
    }

    pub fn prepare_rect(&self, line: Rect, parent: HWND) -> Option<Rect> {
        let hit = split_hit_rect(line, scale(parent, SPLIT_DIVIDER_HIT_DIP));
        let size = (hit.width(), hit.height(), line.width());
        if self.size.get() != Some(size) {
            let (r, g, b) = self.color;
            let opaque = 0xff000000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
            let start = (line.left - hit.left) as usize;
            let end = start + line.width() as usize;
            let painted = paint_layered(self.hwnd, hit.width(), hit.height(), |pixels| {
                // Alpha zero passes mouse input through on layered windows. Alpha one keeps
                // the padding in the hit target while leaving the neighboring pages visible.
                for row in pixels.chunks_exact_mut(hit.width() as usize) {
                    row.fill(0x01000000);
                    row[start..end].fill(opaque);
                }
            });
            if !painted {
                return None;
            }
            self.size.set(Some(size));
        }
        Some(hit)
    }

    pub fn move_to(&self, line: Rect, parent: HWND) {
        if let Some(hit) = self.prepare_rect(line, parent) {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd, None, hit.left, hit.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
            }
        }
    }
}

extern "system" fn divider_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let post = |action| browser::post(Event::SplitResize(action));
    unsafe {
        let pointer_x = || {
            let mut point = POINT { x: (lparam.0 & 0xffff) as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 };
            if let Ok(parent) = GetParent(hwnd) {
                MapWindowPoints(Some(hwnd), Some(parent), std::slice::from_mut(&mut point));
            }
            point.x
        };
        let take_pointer = || {
            let _ = KillTimer(Some(hwnd), DIVIDER_TIMER);
            DIVIDER_POINTER.take()
        };
        match msg {
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                if GetCapture() == hwnd {
                    post(SplitResize::Start(pointer_x()));
                }
            }
            WM_MOUSEMOVE if GetCapture() == hwnd => {
                let x = pointer_x();
                if DIVIDER_POINTER.replace(Some(x)).is_none() && SetTimer(Some(hwnd), DIVIDER_TIMER, DIVIDER_FRAME_MS, None) == 0 {
                    DIVIDER_POINTER.set(None);
                    post(SplitResize::Drag(x));
                }
            }
            WM_TIMER if wparam.0 == DIVIDER_TIMER => {
                if let Some(x) = take_pointer().filter(|_| GetCapture() == hwnd) {
                    post(SplitResize::Drag(x));
                }
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                post(SplitResize::Finish(pointer_x()));
                let _ = ReleaseCapture();
            }
            WM_LBUTTONDBLCLK => post(SplitResize::Reset),
            WM_CAPTURECHANGED => {
                take_pointer();
                post(SplitResize::Cancel);
            }
            WM_CANCELMODE if GetCapture() == hwnd => { let _ = ReleaseCapture(); }
            WM_ERASEBKGND => return LRESULT(1),
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        LRESULT(0)
    }
}

pub fn create_pane(parent: HWND) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PANE_CLASS,
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            None,
            None,
        )
    }
}

/// A tab's own window inside a card pane; its webview fills it. Tabs get one each so the
/// host decides which of two webviews in a pane is on top (`View::send_to_back`), and can
/// show or hide a tab in the same instant as another, without waiting on WebView2. Created
/// hidden; `WS_CLIPSIBLINGS` keeps overlapping tabs from painting over each other.
pub fn create_tab_host(pane: HWND) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PANE_CLASS,
            PCWSTR::null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(pane),
            None,
            None,
            None,
        )
    }
}

/// The color a pane paints where its webview hasn't drawn yet (for example the strip
/// that appears for a frame when the page grows, before the page has been laid out again).
pub fn set_pane_color(pane: HWND, rgb: (u8, u8, u8)) {
    let color = rgb.0 as isize | (rgb.1 as isize) << 8 | (rgb.2 as isize) << 16;
    unsafe {
        // +1 so that black isn't mistaken for "no color set".
        if GetWindowLongPtrW(pane, GWLP_USERDATA) != color + 1 {
            SetWindowLongPtrW(pane, GWLP_USERDATA, color + 1);
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(pane), None, true);
        }
    }
}

pub(super) extern "system" fn pane_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_ERASEBKGND {
            let color = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            if color != 0 {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let brush = CreateSolidBrush(COLORREF((color - 1) as u32));
                let filled = FillRect(windows::Win32::Graphics::Gdi::HDC(wparam.0 as _), &rc, brush);
                let _ = DeleteObject(brush.into());
                if filled != 0 {
                    return LRESULT(1);
                }
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// A translucent child above every webview. It takes the outside click that dismisses
/// the owned popup, so a button underneath the dialog can't also be activated.
pub fn create_dialog_backdrop(parent: HWND) -> Result<HWND> {
    unsafe {
        let pane = CreateWindowExW(
            WS_EX_LAYERED, PANE_CLASS, PCWSTR::null(), WS_CHILD | WS_CLIPSIBLINGS,
            0, 0, 0, 0, Some(parent), None, None, None,
        )?;
        set_pane_color(pane, (0, 0, 0));
        SetLayeredWindowAttributes(pane, COLORREF(0), 62, LWA_ALPHA)?;
        Ok(pane)
    }
}

/// A small window over one corner of a page card that rounds it: the window's color outside
/// the arc, see-through inside, with smooth (anti-aliased) edges. Clipping the card itself
/// with a window region can't anti-alias, which left jagged pixels.
///
/// A layered child of the main window (layered children need Windows 8, declared in
/// app.manifest), above the cards and below the sidebar, so a peeking sidebar covers it. It
/// lets clicks through (`WS_EX_TRANSPARENT`). Created hidden; `paint_corner` gives it pixels.
pub fn create_corner(parent: HWND) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            PANE_CLASS,
            PCWSTR::null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            None,
            None,
        )
    }
}

/// Blend the scene outside the arc, falling back to the plain Space color.
pub fn paint_corner(hwnd: HWND, size: i32, color: Rgb, scene: &[u8], index: usize) {
    if size <= 0 {
        return;
    }
    let alpha = corner_mask(size, index);
    paint_layered(hwnd, size, size, |pixels| {
        // Premultiplied BGRA.
        let mut scene = scene.chunks_exact(4);
        for (p, &a) in pixels.iter_mut().zip(&alpha) {
            let (r, g, b) = scene.next().map_or(color, |c| (c[0], c[1], c[2]));
            let m = |c: u8| (c as u32 * a as u32 + 127) / 255;
            *p = (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b);
        }
    });
}

pub fn paint_solid(hwnd: HWND, width: i32, height: i32, (r, g, b): Rgb) -> bool {
    let pixel = 0xff000000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    paint_layered(hwnd, width, height, |pixels| pixels.fill(pixel))
}

fn paint_layered(hwnd: HWND, width: i32, height: i32, fill: impl FnOnce(&mut [u32])) -> bool {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let painted = if let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            fill(std::slice::from_raw_parts_mut(bits as *mut u32, width as usize * height as usize));
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let result = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                None,
                Some(&SIZE { cx: width, cy: height }),
                Some(dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            result.is_ok()
        } else {
            false
        };
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        painted
    }
}

/// How much of each pixel (row by row, `size` square) lies outside the corner's arc, 0-255:
/// the part the window's color covers. 4×4 samples per pixel smooth the edge.
fn corner_mask(size: i32, index: usize) -> Vec<u8> {
    const N: i32 = 4;
    let r = size as f32;
    let center_x = if index & 1 == 0 { r } else { 0.0 };
    let center_y = if index & 2 == 0 { r } else { 0.0 };
    let mut out = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            // Distance from the arc's center, which sits at the corner's inner end.
            let mut outside = 0;
            for sy in 0..N {
                for sx in 0..N {
                    let px = x as f32 + (sx as f32 + 0.5) / N as f32 - center_x;
                    let py = y as f32 + (sy as f32 + 0.5) / N as f32 - center_y;
                    if px * px + py * py > r * r {
                        outside += 1;
                    }
                }
            }
            out.push((outside * 255 / (N * N)) as u8);
        }
    }
    out
}

/// Move several panes at once, so the screen never shows some moved and others not.
/// Each move can put the window after another in the stacking order (`None` keeps its place),
/// and show (`Some(true)`) or hide (`Some(false)`) it.
pub fn move_panes(moves: &[(HWND, RECT, Option<HWND>, Option<bool>)]) {
    unsafe {
        let Ok(mut dwp) = BeginDeferWindowPos(moves.len() as i32) else { return };
        for &(pane, r, after, show) in moves {
            let visible = GetWindowLongPtrW(pane, GWL_STYLE) & WS_VISIBLE.0 as isize != 0;
            let visibility = match show.filter(|&show| show != visible) {
                Some(true) => SWP_SHOWWINDOW,
                Some(false) => SWP_HIDEWINDOW,
                None => SET_WINDOW_POS_FLAGS(0),
            };
            let w = (r.right - r.left).max(0);
            let h = (r.bottom - r.top).max(0);
            let mut current = RECT::default();
            let mut geometry = SET_WINDOW_POS_FLAGS(0);
            if GetWindowRect(pane, &mut current).is_ok() {
                let mut origin = POINT { x: current.left, y: current.top };
                if let Ok(parent) = GetParent(pane) {
                    MapWindowPoints(None, Some(parent), std::slice::from_mut(&mut origin));
                }
                if origin.x == r.left && origin.y == r.top {
                    geometry |= SWP_NOMOVE;
                }
                if current.right - current.left == w && current.bottom - current.top == h {
                    geometry |= SWP_NOSIZE;
                }
            }
            if visibility.0 == 0 && geometry.contains(SWP_NOMOVE | SWP_NOSIZE) {
                continue;
            }
            let order = if after.is_none() { SWP_NOZORDER } else { SET_WINDOW_POS_FLAGS(0) };
            // Preserve the client pixels of panes that only move. Copying them during a resize
            // can drag a white strip from the old edge ahead of WebView2's new frame.
            let resize = if geometry.contains(SWP_NOSIZE) { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOCOPYBITS };
            match DeferWindowPos(
                dwp,
                pane,
                after,
                r.left,
                r.top,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | geometry | visibility | order | resize,
            ) {
                Ok(next) => dwp = next,
                Err(_) => return,
            }
        }
        let _ = EndDeferWindowPos(dwp);
    }
}

// ------------------------------------------------------------------ command bar popup

/// The command bar lives in its own top-level window, owned by the browser window, so
/// Windows draws it with real rounded corners and a soft shadow over the page. It stays
/// "shown" but cloaked while closed, so its page keeps rendering and opens instantly.
pub fn create_popup(owner: HWND, dark: bool) -> Result<HWND> {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            POPUP_CLASS,
            w!("Command bar"),
            // The thick frame gives DWM's shadow and rounded corners; WM_NCCALCSIZE hides it.
            WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
            -32000,
            -32000,
            100,
            100,
            Some(owner),
            None,
            None,
            None,
        )?;
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            size_of_val(&round) as u32,
        );
        let dark = BOOL::from(dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        set_cloaked(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        Ok(hwnd)
    }
}

pub fn set_cloaked(hwnd: HWND, cloaked: bool) {
    let value = BOOL::from(cloaked);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &value as *const _ as *const _, 4);
    }
}

/// Window procedure pieces shared by the popup: no visible frame, no resizing.
pub fn popup_default(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ------------------------------------------------------------------ main window frame

fn has_frame(hwnd: HWND) -> bool {
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    style & WS_THICKFRAME.0 != 0
}

fn is_maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

/// WM_NCCALCSIZE: drop the title bar but keep the invisible resize borders on the left,
/// right and bottom.
pub fn on_nccalcsize(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if wparam.0 == 0 || !has_frame(hwnd) {
            return DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
        }
        let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
        let top = params.rgrc[0].top;
        DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
        params.rgrc[0].top = top;
        if is_maximized(hwnd) {
            // A maximized window hangs over the screen edge by its border width.
            let dpi = GetDpiForWindow(hwnd);
            params.rgrc[0].top +=
                GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        }
        LRESULT(0)
    }
}

/// WM_NCHITTEST for the parts of the window no webview covers: the margins around the card.
pub fn on_nchittest(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let hit = DefWindowProcW(hwnd, WM_NCHITTEST, wparam, lparam);
        if hit.0 as u32 != HTCLIENT || !has_frame(hwnd) {
            return hit;
        }
        let mut pt = POINT { x: (lparam.0 & 0xffff) as i16 as i32, y: ((lparam.0 >> 16) & 0xffff) as i16 as i32 };
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);

        let margin = scale(hwnd, CARD_MARGIN_DIP);
        let edge = scale(hwnd, TOP_RESIZE_DIP);
        let corner = scale(hwnd, 16);
        if is_maximized(hwnd) {
            return LRESULT(if pt.y < margin { HTCAPTION } else { HTCLIENT } as isize);
        }
        let left = pt.x < corner;
        let right = pt.x >= rc.right - corner;
        let code = if pt.y < edge {
            if left { HTTOPLEFT } else if right { HTTOPRIGHT } else { HTTOP }
        } else if pt.y >= rc.bottom - margin {
            if left { HTBOTTOMLEFT } else if right { HTBOTTOMRIGHT } else { HTBOTTOM }
        } else if pt.x >= rc.right - margin {
            HTRIGHT
        } else if pt.y < margin {
            HTCAPTION
        } else {
            HTCLIENT
        };
        LRESULT(code as isize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_mask_covers_the_outside_of_each_arc() {
        let size = 8;
        let mask = corner_mask(size, 0);
        let at = |x, y| mask[(y * size + x) as usize];
        assert_eq!(at(0, 0), 255);
        assert_eq!(at(7, 0), 0);
        assert_eq!(at(0, 7), 0);
        assert_eq!(at(7, 7), 0);
        assert!((1..255).contains(&at(2, 1)));
        for index in 0..4 {
            let corner = corner_mask(size, index);
            for y in 0..size {
                for x in 0..size {
                    let expected = at(if index & 1 == 0 { x } else { 7 - x }, if index & 2 == 0 { y } else { 7 - y });
                    assert_eq!(corner[(y * size + x) as usize], expected);
                }
            }
        }
    }
}
