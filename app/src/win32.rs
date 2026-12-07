//! The two Win32 calls Tauri does not expose: re-asserting `HWND_TOPMOST`
//! (tao only applies it when the flag changes, and a fullscreen-ish game keeps
//! pushing itself above) and moving + resizing in one call.
#![expect(unsafe_code, reason = "Win32 FFI, confined to this module")]

use std::ffi::c_void;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, LWA_ALPHA, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SetLayeredWindowAttributes, SetWindowPos,
};

use crate::overlay::geometry::PhysicalRect;

/// Raw window handle, as returned by `WebviewWindow::hwnd().0`.
pub type RawHwnd = *mut c_void;

/// tao makes a click-through window `WS_EX_LAYERED` without ever calling
/// `SetLayeredWindowAttributes`, and Windows does not draw a layered window
/// until it has attributes: the overlay would stay invisible.
pub fn show_layered(hwnd: RawHwnd) -> bool {
    // SAFETY: valid handle as above; fully opaque layer, per-pixel alpha of the
    // webview content is kept.
    unsafe { SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0 }
}

/// Puts the window back at the top of the topmost band without activating it.
pub fn reassert_topmost(hwnd: RawHwnd) -> bool {
    // SAFETY: `hwnd` comes from a live Tauri window; SetWindowPos validates the
    // handle and fails cleanly on a destroyed one. ASYNCWINDOWPOS keeps the
    // caller from blocking on the window's UI thread.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        ) != 0
    }
}

/// Moves and resizes in a single call (two calls grow the window by a pixel
/// on fractional scaling) and keeps it topmost.
pub fn set_bounds_topmost(hwnd: RawHwnd, rect: PhysicalRect) -> bool {
    let w = i32::try_from(rect.width).unwrap_or(i32::MAX);
    let h = i32::try_from(rect.height).unwrap_or(i32::MAX);
    // SAFETY: as above; coordinates are plain integers.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            rect.x,
            rect.y,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        ) != 0
    }
}
