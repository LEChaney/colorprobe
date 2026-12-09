//! Keep the main window steady while it is dragged between displays with
//! different scaling (DPI).
//!
//! Windows tells a window its display's scaling changed the moment more
//! than half of it crosses onto the other display. The window then resizes
//! to keep the same size in logical units, which can push it back across the
//! boundary, which changes the scaling back, and so on: the window flickers
//! between two sizes under the mouse.
//!
//! The fix: while the window is being moved, hold back the "scaling changed"
//! message. When the move ends, if the window has landed on a display with
//! different scaling, pass it on once.

/// Watch the main window's messages. Call once, on the thread that owns it.
pub fn install(window: &impl raw_window_handle::HasWindowHandle) {
    #[cfg(windows)]
    if let Ok(handle) = window.window_handle()
        && let raw_window_handle::RawWindowHandle::Win32(h) = handle.as_raw()
    {
        imp::install(h.hwnd.get());
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SendMessageW, WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE,
    };

    /// The window is being dragged or resized by the user.
    static MOVING: AtomicBool = AtomicBool::new(false);
    /// The scaling the window is currently laid out for.
    static APPLIED_DPI: AtomicU32 = AtomicU32::new(0);

    pub fn install(hwnd: isize) {
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: `hwnd` is the live main window, and this runs on its thread.
        unsafe {
            APPLIED_DPI.store(GetDpiForWindow(hwnd), Ordering::Relaxed);
            let _ = SetWindowSubclass(hwnd, Some(window_proc), 1, 0);
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_ENTERSIZEMOVE => MOVING.store(true, Ordering::Relaxed),
            // Hold it back until the drag ends.
            WM_DPICHANGED if MOVING.load(Ordering::Relaxed) => return LRESULT(0),
            WM_DPICHANGED => APPLIED_DPI.store((wparam.0 & 0xFFFF) as u32, Ordering::Relaxed),
            WM_EXITSIZEMOVE => {
                MOVING.store(false, Ordering::Relaxed);
                // SAFETY: forwarding the message we were given.
                let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                apply_pending_dpi(hwnd);
                return result;
            }
            _ => {}
        }
        // SAFETY: forwarding the message we were given.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// If the window ended up on a display with different scaling, send the
    /// message Windows would have sent, with the window kept where it was
    /// dropped and its size scaled.
    fn apply_pending_dpi(hwnd: HWND) {
        // SAFETY: plain queries and a synchronous message to our own window;
        // `suggested` outlives the SendMessageW call.
        unsafe {
            let new = GetDpiForWindow(hwnd);
            let old = APPLIED_DPI.load(Ordering::Relaxed);
            if new == 0 || old == 0 || new == old {
                return;
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return;
            }
            let scale = |v: i32| (i64::from(v) * i64::from(new) / i64::from(old)) as i32;
            let suggested = RECT {
                left: rect.left,
                top: rect.top,
                right: rect.left + scale(rect.right - rect.left),
                bottom: rect.top + scale(rect.bottom - rect.top),
            };
            let both = (new | (new << 16)) as usize;
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM(both)),
                Some(LPARAM(&suggested as *const RECT as isize)),
            );
        }
    }
}
