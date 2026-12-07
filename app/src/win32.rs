//! The Win32 calls Tauri does not expose: re-asserting `HWND_TOPMOST` (tao
//! only applies it when the flag changes, and a fullscreen-ish game keeps
//! pushing itself above), moving + resizing in one call, and listing the
//! running processes.
#![expect(unsafe_code, reason = "Win32 FFI, confined to this module")]

use std::ffi::c_void;
use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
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

/// Whether a running process has an executable name `matches` accepts
/// (`name.exe`, no path). Lists processes without opening them.
pub fn any_process(mut matches: impl FnMut(&str) -> bool) -> io::Result<bool> {
    // SAFETY: plain call; the handle is checked before use.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(u32::MAX),
        ..PROCESSENTRY32W::default()
    };
    // SAFETY: valid snapshot handle; `entry` is a live, sized PROCESSENTRY32W.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0;
    let mut found = false;
    while more && !found {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        found = matches(&String::from_utf16_lossy(&entry.szExeFile[..len]));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) } != 0;
    }
    // SAFETY: the snapshot handle is owned here and closed once.
    unsafe { CloseHandle(snapshot) };
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_own_process_only_when_asked() {
        let exe = std::env::current_exe().expect("test executable path");
        let name = exe.file_name().and_then(|n| n.to_str()).expect("UTF-8 file name");
        assert!(any_process(|n| n.eq_ignore_ascii_case(name)).expect("process snapshot"));
        assert!(!any_process(|_| false).expect("process snapshot"));
    }
}
