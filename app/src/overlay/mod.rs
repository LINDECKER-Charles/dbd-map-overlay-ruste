//! The overlay (transparent, topmost, click-through) and OBS windows, and the
//! frames they render. Each page asks for the current frame when it loads, so
//! a map sent while a window was opening is never lost.

pub mod geometry;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::webview::Color;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
};

use self::geometry::{FrameLayout, PhysicalRect};

pub const OVERLAY_LABEL: &str = "overlay";
pub const OBS_LABEL: &str = "obs";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Overlay,
    Obs,
}

impl Surface {
    fn label(self) -> &'static str {
        match self {
            Self::Overlay => OVERLAY_LABEL,
            Self::Obs => OBS_LABEL,
        }
    }

    fn event(self) -> &'static str {
        match self {
            Self::Overlay => "overlay-frame",
            Self::Obs => "obs-frame",
        }
    }
}

/// What a page shows. `src: None` hides the map but keeps the window.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub src: Option<String>,
    /// Displayed map width, CSS pixels.
    pub width: u32,
    pub opacity: Option<f64>,
    pub rotation: f64,
    pub layout: Option<FrameLayout>,
    /// The overlay catches the mouse so the user can drag it.
    pub positioning: bool,
}

#[derive(Debug)]
pub struct OverlayHost {
    app: AppHandle,
    overlay: Mutex<Frame>,
    obs: Mutex<Frame>,
    keeper_started: AtomicBool,
}

impl OverlayHost {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            overlay: Mutex::new(Frame::default()),
            obs: Mutex::new(Frame::default()),
            keeper_started: AtomicBool::new(false),
        }
    }

    /// Creates the overlay window if it does not exist. It starts as a 1×1
    /// click-through window and is sized by the first frame.
    pub fn ensure_overlay(&self) -> tauri::Result<()> {
        if self.app.get_webview_window(OVERLAY_LABEL).is_some() {
            return Ok(());
        }
        let window =
            WebviewWindowBuilder::new(&self.app, OVERLAY_LABEL, WebviewUrl::App("overlay/overlay.html".into()))
                .title("DBD Map Overlay")
                .inner_size(1.0, 1.0)
                .position(0.0, 0.0)
                .decorations(false)
                .transparent(true)
                .background_color(Color(0, 0, 0, 0))
                .shadow(false)
                .resizable(false)
                .maximizable(false)
                .minimizable(false)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .skip_taskbar(true)
                .focusable(false)
                .focused(false)
                .build()?;
        window.set_ignore_cursor_events(true)?;
        #[cfg(windows)]
        if !crate::win32::show_layered(window.hwnd()?.0) {
            tracing::warn!("overlay: SetLayeredWindowAttributes failed");
        }
        self.start_topmost_keeper();
        Ok(())
    }

    /// Opens the OBS capture window, or brings it forward.
    pub fn open_obs(&self) -> tauri::Result<()> {
        if let Some(window) = self.app.get_webview_window(OBS_LABEL) {
            window.unminimize()?;
            return window.set_focus();
        }
        WebviewWindowBuilder::new(&self.app, OBS_LABEL, WebviewUrl::App("overlay/obs.html".into()))
            .title("DBD Map Overlay — OBS")
            .inner_size(700.0, 700.0)
            .background_color(Color(0, 255, 0, 255))
            .build()?;
        Ok(())
    }

    /// Frame to replay when a page (re)loads.
    pub fn current(&self, surface: Surface) -> Frame {
        lock(self.slot(surface)).clone()
    }

    /// Shows `frame` on the overlay, resizing the window first when `bounds` is given.
    pub fn present_overlay(&self, frame: Frame, bounds: Option<PhysicalRect>) {
        if let Some(bounds) = bounds {
            self.apply_bounds(bounds);
        }
        self.present(Surface::Overlay, frame);
    }

    pub fn present_obs(&self, frame: Frame) {
        self.present(Surface::Obs, frame);
    }

    /// Lets the overlay catch the mouse (positioning) or pass it through.
    pub fn set_positioning(&self, on: bool) {
        if let Some(window) = self.app.get_webview_window(OVERLAY_LABEL) {
            if let Err(e) = window.set_ignore_cursor_events(!on) {
                tracing::warn!(error = %e, "overlay: cannot toggle click-through");
            }
            #[cfg(windows)]
            if let Ok(hwnd) = window.hwnd() {
                crate::win32::show_layered(hwnd.0);
            }
        }
        let frame = {
            let mut slot = lock(&self.overlay);
            slot.positioning = on;
            slot.clone()
        };
        self.emit(Surface::Overlay, &frame);
    }

    fn present(&self, surface: Surface, frame: Frame) {
        self.emit(surface, &frame);
        *lock(self.slot(surface)) = frame;
    }

    fn emit(&self, surface: Surface, frame: &Frame) {
        if self.app.get_webview_window(surface.label()).is_none() {
            return;
        }
        if let Err(e) = self
            .app
            .emit_to(EventTarget::webview_window(surface.label()), surface.event(), frame)
        {
            tracing::warn!(error = %e, ?surface, "overlay: cannot send frame");
        }
    }

    fn slot(&self, surface: Surface) -> &Mutex<Frame> {
        match surface {
            Surface::Overlay => &self.overlay,
            Surface::Obs => &self.obs,
        }
    }

    fn apply_bounds(&self, bounds: PhysicalRect) {
        let Some(window) = self.app.get_webview_window(OVERLAY_LABEL) else {
            return;
        };
        #[cfg(windows)]
        if let Ok(hwnd) = window.hwnd() {
            if !crate::win32::set_bounds_topmost(hwnd.0, bounds) {
                tracing::warn!("overlay: SetWindowPos failed");
            }
            return;
        }
        let result = window
            .set_position(PhysicalPosition::new(bounds.x, bounds.y))
            .and_then(|()| window.set_size(PhysicalSize::new(bounds.width, bounds.height)));
        if let Err(e) = result {
            tracing::warn!(error = %e, "overlay: cannot place the window");
        }
    }

    /// Games that grab the top of the z-order push the overlay down; upstream
    /// re-asserted topmost every second on Windows.
    fn start_topmost_keeper(&self) {
        if !cfg!(windows) || self.keeper_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = self.app.clone();
        let started = std::thread::Builder::new()
            .name("overlay-topmost".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    #[cfg(windows)]
                    if let Some(window) = app.get_webview_window(OVERLAY_LABEL)
                        && let Ok(hwnd) = window.hwnd()
                    {
                        crate::win32::reassert_topmost(hwnd.0);
                    }
                    #[cfg(not(windows))]
                    let _ = &app;
                }
            });
        if let Err(e) = started {
            tracing::warn!(error = %e, "overlay: topmost keeper not started");
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
