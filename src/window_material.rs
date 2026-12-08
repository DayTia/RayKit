//! Shared Windows 11 Desktop Acrylic, composed by DWM rather than by the render loop.
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;

type Hwnd = *mut c_void;
type SubclassProc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;

const GWL_STYLE: i32 = -16;
const WM_STYLECHANGING: u32 = 0x007c;
const WM_NCDESTROY: u32 = 0x0082;
const WS_SYSMENU: u32 = 0x0008_0000;
const CAPTION_SUBCLASS: usize = 0x524b_4341;
const REFRESH_FRAME: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020;
// SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED.
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMWCP_ROUND: i32 = 2;
// The COLORREF sentinel is 0xFFFF_FFFE; as a 32-bit i32 it is -2.
const DWMWA_COLOR_NONE: i32 = -2;
const DWMSBT_NONE: i32 = 1;
const DWMSBT_TRANSIENTWINDOW: i32 = 3;
const GRAPHITE_ALPHA: u8 = 222;

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[repr(C)]
struct StyleChange {
    old: u32,
    new: u32,
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: Hwnd, attribute: u32, value: *const c_void, bytes: u32) -> i32;
    fn DwmExtendFrameIntoClientArea(hwnd: Hwnd, margins: *const Margins) -> i32;
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: Hwnd, proc: SubclassProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: Hwnd, proc: SubclassProc, id: usize) -> i32;
    fn DefSubclassProc(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
    fn SetWindowLongW(hwnd: Hwnd, index: i32, value: i32) -> i32;
    fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
}

fn set(hwnd: Hwnd, attribute: u32, value: i32) -> bool {
    // Each supported attribute takes a Win32 BOOL or enum of 32 bits.
    unsafe { DwmSetWindowAttribute(hwnd, attribute, (&value as *const i32).cast(), 4) >= 0 }
}

fn custom_caption_style(style: u32) -> u32 {
    style & !WS_SYSMENU
}

unsafe extern "system" fn keep_custom_caption(
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    _: usize,
) -> isize {
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(hwnd, keep_custom_caption, id) };
    }
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_STYLECHANGING && wparam as i32 == GWL_STYLE && lparam != 0 {
        // WM_STYLECHANGING provides a mutable STYLESTRUCT until this handler
        // returns. Winit may regenerate the system menu when changing state.
        let style = unsafe { &mut *(lparam as *mut StyleChange) };
        style.new = custom_caption_style(style.new);
    }
    result
}

fn refresh_frame(hwnd: Hwnd) -> bool {
    unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, REFRESH_FRAME) != 0 }
}

fn restore_caption_style(hwnd: Hwnd, original_system_menu: bool) {
    unsafe {
        RemoveWindowSubclass(hwnd, keep_custom_caption, CAPTION_SUBCLASS);
        if original_system_menu {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            SetWindowLongW(hwnd, GWL_STYLE, (style | WS_SYSMENU) as i32);
        }
    }
    let _ = refresh_frame(hwnd);
}

pub(crate) fn enabled() -> bool {
    !std::env::var_os("RAYKIT_SOLID_WINDOW").is_some_and(|v| v == "1")
}

pub(crate) fn install(window: &impl HasWindowHandle) -> bool {
    if !enabled() {
        return false;
    }
    let Ok(handle) = window.window_handle() else { return false; };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false; };
    let hwnd = handle.hwnd.get() as Hwnd;

    // Verify Acrylic is supported before touching any styles. Without the
    // extended frame, winit's normal undecorated window remains unchanged.
    if !set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW) {
        return false;
    }
    if unsafe { SetWindowSubclass(hwnd, keep_custom_caption, CAPTION_SUBCLASS, 0) } == 0 {
        let _ = set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
        return false;
    }

    // An undecorated winit window may still carry WS_SYSMENU, which DWM uses
    // to paint caption buttons when we extend glass across the client area.
    // Preserve all other bits, including the system's resize/maximize state.
    let original = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    if original & WS_SYSMENU != 0 {
        unsafe { SetWindowLongW(hwnd, GWL_STYLE, custom_caption_style(original) as i32) };
    }
    let masked = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let margins = Margins { left: -1, right: -1, top: -1, bottom: -1 };
    if masked == 0 || masked & WS_SYSMENU != 0 || !refresh_frame(hwnd)
        || unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) } < 0
    {
        restore_caption_style(hwnd, original & WS_SYSMENU != 0);
        let _ = set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
        return false;
    }
    let _ = set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    let _ = set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    // The app has custom chrome. Do not add the compositor's separate,
    // focus-colored outline around the acrylic surface.
    let _ = set(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
    true
}

pub(crate) fn graphite(solid: Color32, acrylic: bool) -> Color32 {
    if acrylic {
        Color32::from_rgba_unmultiplied(solid.r(), solid.g(), solid.b(), GRAPHITE_ALPHA)
    } else {
        solid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_caption_keeps_resize_and_minimize_maximize_styles() {
        let resize_and_state = 0x0004_0000 | 0x0002_0000 | 0x0001_0000 | 0x0100_0000;
        assert_eq!(custom_caption_style(resize_and_state | WS_SYSMENU), resize_and_state);
        assert_eq!(custom_caption_style(resize_and_state), resize_and_state);
    }

    #[test]
    fn acrylic_tint_retains_subtle_transparency_and_solid_fallback() {
        let graphite_color = Color32::from_rgb(25, 29, 33);
        assert_eq!(graphite(graphite_color, true).a(), 222);
        assert_eq!(graphite(graphite_color, false), graphite_color);
    }
}
