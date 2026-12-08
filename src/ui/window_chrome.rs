//! Native hit testing for RayKit's own frame. This keeps mouse capture in Windows,
//! not egui, without adding a system title bar.
use std::{
    cell::Cell,
    ffi::c_void,
    time::{Duration, Instant},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

type Hwnd = *mut c_void;
type Proc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }
#[repr(C)]
#[derive(Default)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(window: Hwnd, proc: Proc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(window: Hwnd, proc: Proc, id: usize) -> i32;
    fn DefSubclassProc(window: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn SystemParametersInfoW(action: u32, param: u32, value: *mut c_void, flags: u32) -> i32;
    fn GetClientRect(window: Hwnd, rect: *mut Rect) -> i32;
    fn ScreenToClient(window: Hwnd, point: *mut Point) -> i32;
    fn GetDpiForWindow(window: Hwnd) -> u32;
    fn IsZoomed(window: Hwnd) -> i32;
    fn SetTimer(window: Hwnd, id: usize, milliseconds: u32, callback: Option<unsafe extern "system" fn(Hwnd, u32, usize, u32)>) -> usize;
    fn KillTimer(window: Hwnd, id: usize) -> i32;
    fn DefWindowProcW(window: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn RedrawWindow(window: Hwnd, rect: *const Rect, region: *mut c_void, flags: u32) -> i32;
}

const SUBCLASS_ID: usize = 0x524B;
const WM_NCHITTEST: u32 = 0x0084;
const WM_NCDESTROY: u32 = 0x0082;
const WM_SIZE: u32 = 0x0005;
const WM_PAINT: u32 = 0x000F;
const WM_TIMER: u32 = 0x0113;
const RESIZE_TIMER: usize = 0x524B_535A;
const WM_SIZING: u32 = 0x0214;
const WM_ENTERSIZEMOVE: u32 = 0x0231;
const WM_EXITSIZEMOVE: u32 = 0x0232;
const SIZE_RESTORED: usize = 0;
const HT_CLIENT: isize = 1;
const HT_CAPTION: isize = 2;
const HT_LEFT: isize = 10;
const HT_RIGHT: isize = 11;
const HT_TOP: isize = 12;
const HT_TOP_LEFT: isize = 13;
const HT_TOP_RIGHT: isize = 14;
const HT_BOTTOM: isize = 15;
const HT_BOTTOM_LEFT: isize = 16;
const HT_BOTTOM_RIGHT: isize = 17;
const RDW_INVALIDATE: u32 = 0x0001;
const SIZE_PAINT_INTERVAL: Duration = Duration::from_millis(33);

thread_local! { static LIVE_RESIZE: Cell<bool> = const { Cell::new(false) }; }
thread_local! { static CLIENT_ANIMATION: Cell<Option<bool>> = const { Cell::new(None) }; }

pub(super) fn client_animation() -> bool {
    CLIENT_ANIMATION.with(|cached| {
        if let Some(value) = cached.get() { return value; }
        // SPI_GETCLIENTAREAANIMATION writes a Win32 BOOL. An unavailable
        // preference leaves the regular app timing in effect.
        let mut enabled: i32 = 1;
        let ok = unsafe { SystemParametersInfoW(0x1042, 0, (&mut enabled as *mut i32).cast(), 0) };
        let enabled = ok == 0 || enabled != 0;
        cached.set(Some(enabled));
        enabled
    })
}

pub(super) fn live_resize() -> bool { LIVE_RESIZE.with(Cell::get) }


fn hit(x: f32, y: f32, w: f32, h: f32, maximized: bool) -> Option<isize> {
    if x < 0. || y < 0. || x >= w || y >= h { return None; }
    if !maximized {
        let side = 7.;
        let corner = 14.;
        let left = x < side;
        let right = x >= w - side;
        let top = y < side;
        let bottom = y >= h - side;
        if (left && y < corner) || (top && x < corner) { return Some(HT_TOP_LEFT); }
        if (right && y < corner) || (top && x >= w - corner) { return Some(HT_TOP_RIGHT); }
        if (left && y >= h - corner) || (bottom && x < corner) { return Some(HT_BOTTOM_LEFT); }
        if (right && y >= h - corner) || (bottom && x >= w - corner) { return Some(HT_BOTTOM_RIGHT); }
        if left { return Some(HT_LEFT); }
        if right { return Some(HT_RIGHT); }
        if top { return Some(HT_TOP); }
        if bottom { return Some(HT_BOTTOM); }
    }
    // These are logical pixels. Leave the custom Min/Max/Close controls,
    // and the entire workspace, available for ordinary client clicks.
    Some(if y < 49. && x < w - 136. { HT_CAPTION } else { HT_CLIENT })
}

#[derive(Default)]
struct State {
    moving: Cell<bool>,
    last_size: Cell<Option<Instant>>,
    pending: Cell<Option<(usize, isize)>>,
    timer_armed: Cell<bool>,
}

impl State {
    fn enter(&self) {
        self.last_size.set(None);
        self.pending.set(None);
        self.moving.set(true);
    }

    fn size(&self, now: Instant, wparam: usize, lparam: isize) -> bool {
        if !self.moving.get() || wparam != SIZE_RESTORED {
            self.pending.set(None);
            return true;
        }
        if self.last_size.get().is_none_or(|at| now.saturating_duration_since(at) >= SIZE_PAINT_INTERVAL) {
            self.last_size.set(Some(now));
            self.pending.set(None);
            true
        } else {
            self.pending.set(Some((wparam, lparam)));
            false
        }
    }

    fn exit(&self) -> Option<(usize, isize)> {
        self.moving.set(false);
        self.last_size.set(None);
        self.pending.take()
    }
}

pub(super) fn install(window: &impl HasWindowHandle) -> bool {
    let Ok(handle) = window.window_handle() else { return false; };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false; };
    let state = Box::into_raw(Box::new(State::default()));
    // eframe creates and calls us on the HWND owner thread. The subclass owns
    // the allocation until WM_NCDESTROY, or we free it if installation fails.
    if unsafe { SetWindowSubclass(handle.hwnd.get() as Hwnd, subclass, SUBCLASS_ID, state as usize) } != 0 {
        true
    } else {
        drop(unsafe { Box::from_raw(state) });
        false
    }
}

unsafe extern "system" fn subclass(
    window: Hwnd, message: u32, wparam: usize, lparam: isize, id: usize, data: usize,
) -> isize {
    if message == WM_NCDESTROY {
        LIVE_RESIZE.with(|flag| flag.set(false));
        unsafe { KillTimer(window, RESIZE_TIMER) };
        unsafe { RemoveWindowSubclass(window, subclass, id) };
        drop(unsafe { Box::from_raw(data as *mut State) });
        return unsafe { DefSubclassProc(window, message, wparam, lparam) };
    }
    // Avoid holding a mutable borrow across DefSubclassProc: Win32 can reenter
    // the callback while processing the end of a move/resize.
    let state = unsafe { &*(data as *const State) };
    match message {
        0x001a => CLIENT_ANIMATION.with(|cached| cached.set(None)), // WM_SETTINGCHANGE
        WM_NCHITTEST => {
            let mut point = Point { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 };
            let mut area = Rect::default();
            if unsafe { ScreenToClient(window, &mut point) } != 0
                && unsafe { GetClientRect(window, &mut area) } != 0 {
                let dpi = unsafe { GetDpiForWindow(window) };
                let scale = if dpi == 0 { 1. } else { dpi as f32 / 96. };
                let max = unsafe { IsZoomed(window) } != 0;
                if let Some(hit) = hit(point.x as f32 / scale, point.y as f32 / scale,
                    area.right as f32 / scale, area.bottom as f32 / scale, max) {
                    return hit;
                }
            }
        }
        WM_ENTERSIZEMOVE => state.enter(),
        WM_SIZING => LIVE_RESIZE.with(|flag| flag.set(true)),
        WM_SIZE if !state.size(Instant::now(), wparam, lparam) => {
            if !state.timer_armed.replace(true)
                && unsafe { SetTimer(window, RESIZE_TIMER, SIZE_PAINT_INTERVAL.as_millis() as u32, None) } == 0 {
                // Failed timer scheduling must not leave a stale surface.
                state.timer_armed.set(false);
                state.pending.set(None);
                return unsafe { DefSubclassProc(window, message, wparam, lparam) };
            }
            return 0;
        }
        WM_TIMER if wparam == RESIZE_TIMER => {
            unsafe { KillTimer(window, RESIZE_TIMER) };
            state.timer_armed.set(false);
            if let Some((wp, lp)) = state.pending.take() {
                state.last_size.set(Some(Instant::now()));
                unsafe { DefSubclassProc(window, WM_SIZE, wp, lp) };
                unsafe { RedrawWindow(window, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE) };
            }
            return 0;
        }
        WM_PAINT if state.moving.get() && state.pending.get().is_some() => {
            // Validate the update region but don't paint an egui viewport
            // whose GL buffer still has the previous size.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
        WM_EXITSIZEMOVE => {
            LIVE_RESIZE.with(|flag| flag.set(false));
            unsafe { KillTimer(window, RESIZE_TIMER) };
            state.timer_armed.set(false);
            let pending = state.exit();
            let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
            if let Some((wp, lp)) = pending {
                unsafe { DefSubclassProc(window, WM_SIZE, wp, lp) };
            }
            unsafe { RedrawWindow(window, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE) };
            return result;
        }
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_logical_regions_reserve_caption_buttons_and_all_resize_edges() {
        for (x, y, want) in [
            (3., 3., HT_TOP_LEFT), (400., 3., HT_TOP), (1097., 3., HT_TOP_RIGHT),
            (3., 350., HT_LEFT), (1097., 350., HT_RIGHT),
            (3., 727., HT_BOTTOM_LEFT), (400., 727., HT_BOTTOM), (1097., 727., HT_BOTTOM_RIGHT),
            (86., 25., HT_CAPTION), (1050., 25., HT_CLIENT), (300., 80., HT_CLIENT),
        ] {
            assert_eq!(hit(x, y, 1100., 730., false), Some(want));
        }
        assert_eq!(hit(3., 300., 1100., 730., true), Some(HT_CLIENT));
        assert_eq!(hit(-1., 20., 1100., 730., false), None);
    }

    #[test]
    fn interactive_resizes_deliver_latest_geometry_on_release() {
        let timer = State::default();
        let now = Instant::now();
        assert!(timer.size(now, SIZE_RESTORED, 1));
        timer.enter();
        assert!(timer.size(now, SIZE_RESTORED, 2));
        assert!(!timer.size(now + Duration::from_millis(1), SIZE_RESTORED, 3));
        assert!(!timer.size(now + Duration::from_millis(15), SIZE_RESTORED, 4));
        assert_eq!(timer.exit(), Some((SIZE_RESTORED, 4)));
        assert!(timer.size(now, SIZE_RESTORED, 5));
        timer.enter();
        assert!(timer.size(now, SIZE_RESTORED, 6));
        assert!(timer.size(now + SIZE_PAINT_INTERVAL, SIZE_RESTORED, 7));
        assert_eq!(timer.exit(), None);
    }
}
