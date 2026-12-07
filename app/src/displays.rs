//! Displays as the overlay and the settings screen see them.

use dbd_core::ipc::DisplayInfo;
use tauri::{AppHandle, Monitor};

use crate::overlay::geometry::{Display, PhysicalRect};

/// Displays in the order the platform lists them; the saved `monitor`
/// setting is an index into this list.
pub fn list(app: &AppHandle) -> Vec<Display> {
    match app.available_monitors() {
        Ok(monitors) => monitors.iter().map(to_display).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "displays: cannot list monitors");
            Vec::new()
        }
    }
}

fn to_display(m: &Monitor) -> Display {
    let work = m.work_area();
    Display {
        name: m.name().cloned().filter(|n| !n.trim().is_empty()),
        bounds: PhysicalRect {
            x: m.position().x,
            y: m.position().y,
            width: m.size().width,
            height: m.size().height,
        },
        work_area: PhysicalRect {
            x: work.position.x,
            y: work.position.y,
            width: work.size.width,
            height: work.size.height,
        },
        scale_factor: m.scale_factor(),
        refresh_hz: None,
    }
}

/// Labels for the monitor picker: the OS name when it is a readable one,
/// else `n` and the resolution; the UI composes the final text.
pub fn describe(displays: &[Display]) -> Vec<DisplayInfo> {
    displays
        .iter()
        .enumerate()
        .map(|(index, d)| DisplayInfo {
            index: index as u32,
            name: d.name.clone().filter(|n| !n.starts_with(r"\.\")),
            width: d.bounds.width,
            height: d.bounds.height,
            scale_factor: d.scale_factor,
        })
        .collect()
}
