//! Where the overlay window goes and how the map sits inside it, computed in
//! physical pixels of the chosen display so corners are reached exactly.

use dbd_core::Settings;
use dbd_core::overlay::{Align, Rect, Size, overlay_area, rotated_size};
use serde::Serialize;

/// A display as the overlay needs it, in physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub name: Option<String>,
    pub bounds: PhysicalRect,
    pub work_area: PhysicalRect,
    pub scale_factor: f64,
    pub refresh_hz: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    fn to_rect(self) -> Rect {
        Rect {
            x: f64::from(self.x),
            y: f64::from(self.y),
            width: f64::from(self.width),
            height: f64::from(self.height),
        }
    }
}

/// Layout sent to the overlay page, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FrameLayout {
    pub width: f64,
    pub height: f64,
    pub align: Align,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    /// Window bounds, applied in a single call.
    pub bounds: PhysicalRect,
    pub layout: FrameLayout,
}

/// Picks the configured display, falling back to the first one.
pub fn select_display(displays: &[Display], index: u32) -> Option<&Display> {
    displays.get(index as usize).or_else(|| displays.first())
}

/// Bounds of the overlay showing an `image`-sized map with `settings`.
/// The window is exactly the bounding box of the rotated map: any padding
/// would keep the map from reaching the snapped corner.
pub fn compute(settings: &Settings, image: Size, display: &Display, display_count: usize, linux: bool) -> Geometry {
    let scale = if display.scale_factor.is_finite() && display.scale_factor > 0.0 {
        display.scale_factor
    } else {
        1.0
    };
    let width = f64::from(settings.size) * scale;
    let height = if image.width == 0 {
        width
    } else {
        width / f64::from(image.width) * f64::from(image.height)
    };
    let boxed = rotated_size(width, height, settings.rotation);
    let boxed = Size {
        width: boxed.width.max(1),
        height: boxed.height.max(1),
    };
    let area = overlay_area(
        display.bounds.to_rect(),
        Some(display.work_area.to_rect()),
        linux,
        display_count,
    );
    let (x, y) = if settings.draggable {
        (
            settings.overlay_x.unwrap_or(i64::from(display.bounds.x)),
            settings.overlay_y.unwrap_or(i64::from(display.bounds.y)),
        )
    } else {
        let p = settings.placement().position(area, boxed);
        (p.x, p.y)
    };
    Geometry {
        bounds: PhysicalRect {
            x: clamp_i32(x),
            y: clamp_i32(y),
            width: boxed.width,
            height: boxed.height,
        },
        layout: FrameLayout {
            width: f64::from(boxed.width) / scale,
            height: f64::from(boxed.height) / scale,
            align: settings.placement().align(settings.draggable),
        },
    }
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbd_core::overlay::{Corner, Edge};

    fn display(scale: f64) -> Display {
        Display {
            name: None,
            bounds: PhysicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
            },
            work_area: PhysicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2100,
            },
            scale_factor: scale,
            refresh_hz: None,
        }
    }

    const SQUARE: Size = Size {
        width: 1000,
        height: 1000,
    };

    #[test]
    fn corners_are_reached_exactly_at_any_scale() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut s = Settings {
                size: 250,
                position: Corner::BottomRight,
                ..Settings::default()
            };
            let g = compute(&s, SQUARE, &display(scale), 1, false);
            assert_eq!(g.bounds.x + g.bounds.width as i32, 3840, "scale {scale}");
            assert_eq!(g.bounds.y + g.bounds.height as i32, 2100, "scale {scale}");
            assert_eq!(g.layout.align.x, Edge::End);
            s.position = Corner::TopLeft;
            let g = compute(&s, SQUARE, &display(scale), 1, false);
            assert_eq!((g.bounds.x, g.bounds.y), (0, 0));
            assert_eq!(g.layout.align.y, Edge::Start);
        }
    }

    #[test]
    fn window_is_the_rotated_bounding_box_in_physical_pixels() {
        let s = Settings {
            size: 200,
            rotation: 90.0,
            ..Settings::default()
        };
        let g = compute(
            &s,
            Size {
                width: 400,
                height: 200,
            },
            &display(1.5),
            1,
            false,
        );
        assert_eq!((g.bounds.width, g.bounds.height), (150, 300));
        assert!((g.layout.width - 100.0).abs() < 1e-9 && (g.layout.height - 200.0).abs() < 1e-9);
    }

    #[test]
    fn dragged_overlays_use_the_saved_position_and_stay_centered() {
        let s = Settings {
            draggable: true,
            overlay_x: Some(123),
            overlay_y: Some(-40),
            ..Settings::default()
        };
        let g = compute(&s, SQUARE, &display(1.0), 1, false);
        assert_eq!((g.bounds.x, g.bounds.y), (123, -40));
        assert_eq!(g.layout.align.x, Edge::Center);
    }

    #[test]
    fn linux_multi_monitor_uses_the_full_bounds() {
        let s = Settings {
            position: Corner::BottomLeft,
            ..Settings::default()
        };
        let g = compute(&s, SQUARE, &display(1.0), 2, true);
        assert_eq!(g.bounds.y + g.bounds.height as i32, 2160);
    }

    #[test]
    fn missing_display_falls_back_to_the_first() {
        let displays = [display(1.0)];
        assert!(select_display(&displays, 3).is_some());
        assert!(select_display(&[], 0).is_none());
    }
}
