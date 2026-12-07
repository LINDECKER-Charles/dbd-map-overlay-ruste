//! Overlay window geometry: corner presets, glide placement, edge alignment and
//! the bounding box of a rotated map. Port of upstream `overlay-position.js`.

use serde::{Deserialize, Serialize};

/// A rectangle in logical (DIP) coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// Corner preset: 1 top-left, 2 top-right, 3 bottom-left, 4 bottom-right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    /// The preset as glide percentages.
    pub fn glide(self) -> (f64, f64) {
        match self {
            Self::TopLeft => (0.0, 0.0),
            Self::TopRight => (100.0, 0.0),
            Self::BottomLeft => (0.0, 100.0),
            Self::BottomRight => (100.0, 100.0),
        }
    }

    /// Upstream stores the preset as a number or a numeric string; anything
    /// else means top-left.
    pub fn from_loose(value: &str) -> Self {
        value
            .trim()
            .parse::<u8>()
            .ok()
            .and_then(|n| Self::try_from(n).ok())
            .unwrap_or_default()
    }
}

impl TryFrom<u8> for Corner {
    type Error = String;

    fn try_from(n: u8) -> Result<Self, Self::Error> {
        match n {
            1 => Ok(Self::TopLeft),
            2 => Ok(Self::TopRight),
            3 => Ok(Self::BottomLeft),
            4 => Ok(Self::BottomRight),
            _ => Err(format!("corner preset must be 1-4, got {n}")),
        }
    }
}

impl From<Corner> for u8 {
    fn from(c: Corner) -> Self {
        match c {
            Corner::TopLeft => 1,
            Corner::TopRight => 2,
            Corner::BottomLeft => 3,
            Corner::BottomRight => 4,
        }
    }
}

/// Which window edge the map hugs on one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Align {
    pub x: Edge,
    pub y: Edge,
}

/// Placement settings of the overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub corner: Corner,
    /// Horizontal position in percent of the free space; `None` follows the corner.
    pub glide_x: Option<f64>,
    pub glide_y: Option<f64>,
}

/// Clamps a glide to `0..=100`; unset or non-finite falls back to the preset
/// (so installs that predate the sliders keep the corner they had picked).
fn clamp_percent(value: Option<f64>, fallback: f64) -> f64 {
    value
        .filter(|v| v.is_finite())
        .map_or(fallback, |v| v.clamp(0.0, 100.0))
}

fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

impl Placement {
    fn glides(&self) -> (f64, f64) {
        let (px, py) = self.corner.glide();
        (clamp_percent(self.glide_x, px), clamp_percent(self.glide_y, py))
    }

    /// Top-left corner of an `overlay`-sized window inside `area`.
    /// Glides 0 and 100 land exactly on the area edges.
    pub fn position(&self, area: Rect, overlay: Size) -> Point {
        let free_w = (area.width - f64::from(overlay.width)).max(0.0);
        let free_h = (area.height - f64::from(overlay.height)).max(0.0);
        let (gx, gy) = self.glides();
        Point {
            x: (area.x + js_round(gx / 100.0 * free_w)) as i64,
            y: (area.y + js_round(gy / 100.0 * free_h)) as i64,
        }
    }

    /// Edge the map hugs inside its window. The OS rounds the window outward on
    /// fractional scaling, so a centered map would never touch the snapped edge.
    /// A dragged overlay has no snapped edge and stays centered.
    pub fn align(&self, draggable: bool) -> Align {
        if draggable {
            return Align {
                x: Edge::Center,
                y: Edge::Center,
            };
        }
        let edge = |g: f64| {
            if g <= 0.0 {
                Edge::Start
            } else if g >= 100.0 {
                Edge::End
            } else {
                Edge::Center
            }
        };
        let (gx, gy) = self.glides();
        Align {
            x: edge(gx),
            y: edge(gy),
        }
    }
}

/// The box the overlay is placed in: the work area, except on multi-monitor
/// Linux where X11/XWayland derive it from the desktop-wide `_NET_WORKAREA`
/// and cut the bottom off taller screens (upstream issue #32).
pub fn overlay_area(bounds: Rect, work_area: Option<Rect>, linux: bool, display_count: usize) -> Rect {
    if linux && display_count > 1 {
        bounds
    } else {
        work_area.unwrap_or(bounds)
    }
}

/// Bounding box of a `width × height` image rotated by `degrees`.
pub fn rotated_size(width: f64, height: f64, degrees: f64) -> Size {
    let a = if degrees.is_finite() { degrees.to_radians() } else { 0.0 };
    let (cos, sin) = (a.cos().abs(), a.sin().abs());
    Size {
        width: js_round(width * cos + height * sin) as u32,
        height: js_round(width * sin + height * cos) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };
    const SQUARE: Size = Size {
        width: 320,
        height: 320,
    };

    fn pos(corner: u8, gx: Option<f64>, gy: Option<f64>) -> (i64, i64) {
        let p = Placement {
            corner: Corner::try_from(corner).unwrap(),
            glide_x: gx,
            glide_y: gy,
        }
        .position(WORK, SQUARE);
        (p.x, p.y)
    }

    #[test]
    fn unset_glide_follows_the_corner_preset() {
        assert_eq!(pos(1, None, None), (0, 0));
        assert_eq!(pos(2, None, None), (1600, 0));
        assert_eq!(pos(3, None, None), (0, 760));
        assert_eq!(pos(4, None, None), (1600, 760));
    }

    #[test]
    fn loose_presets_parse_like_upstream() {
        assert_eq!(Corner::from_loose("4"), Corner::BottomRight);
        assert_eq!(Corner::from_loose("2").glide(), (100.0, 0.0));
        assert_eq!(Corner::from_loose("3").glide(), (0.0, 100.0));
        assert_eq!(Corner::from_loose("bogus"), Corner::TopLeft);
    }

    #[test]
    fn glide_edges_and_free_space() {
        assert_eq!(pos(1, Some(0.0), Some(0.0)), (0, 0));
        assert_eq!(pos(1, Some(100.0), Some(100.0)), (1600, 760));
        assert_eq!(pos(1, Some(50.0), Some(25.0)), (800, 190));
    }

    #[test]
    fn glide_overrides_the_preset_per_axis() {
        assert_eq!(pos(4, Some(0.0), Some(0.0)), (0, 0));
        assert_eq!(pos(4, Some(50.0), Some(50.0)), (800, 380));
        assert_eq!(pos(4, Some(50.0), None), (800, 760));
    }

    #[test]
    fn garbage_and_out_of_range_glides() {
        assert_eq!(pos(3, None, Some(f64::NAN)), (0, 760));
        assert_eq!(pos(1, Some(250.0), Some(-250.0)), (1600, 0));
    }

    #[test]
    fn work_area_offsets_are_respected() {
        let wa = Rect {
            x: 1920.0,
            y: 40.0,
            width: 1920.0,
            height: 1040.0,
        };
        let p = Placement {
            corner: Corner::TopLeft,
            glide_x: Some(100.0),
            glide_y: Some(100.0),
        }
        .position(wa, SQUARE);
        assert_eq!((p.x, p.y), (1920 + 1600, 40 + 720));
    }

    #[test]
    fn oversized_overlay_pins_to_the_origin() {
        let p = Placement {
            corner: Corner::BottomRight,
            glide_x: Some(100.0),
            glide_y: Some(100.0),
        }
        .position(
            WORK,
            Size {
                width: 2500,
                height: 1500,
            },
        );
        assert_eq!((p.x, p.y), (0, 0));
    }

    #[test]
    fn rotated_size_swaps_and_grows() {
        let s = |w, h| Size { width: w, height: h };
        assert_eq!(rotated_size(300.0, 200.0, 0.0), s(300, 200));
        assert_eq!(rotated_size(300.0, 200.0, 180.0), s(300, 200));
        assert_eq!(rotated_size(300.0, 200.0, 90.0), s(200, 300));
        assert_eq!(rotated_size(300.0, 200.0, 270.0), s(200, 300));
        let diag = (100.0 * std::f64::consts::SQRT_2 + 0.5).floor() as u32;
        assert_eq!(rotated_size(100.0, 100.0, 45.0), s(diag, diag));
        assert_eq!(rotated_size(300.0, 200.0, f64::NAN), s(300, 200));
    }

    #[test]
    fn align_hugs_the_snapped_edges() {
        use Edge::{Center, End, Start};
        let a = |corner: u8, gx, gy, drag| {
            Placement {
                corner: Corner::try_from(corner).unwrap(),
                glide_x: gx,
                glide_y: gy,
            }
            .align(drag)
        };
        let al = |x, y| Align { x, y };
        assert_eq!(a(1, Some(0.0), Some(0.0), false), al(Start, Start));
        assert_eq!(a(1, Some(100.0), Some(100.0), false), al(End, End));
        assert_eq!(a(4, None, None, false), al(End, End));
        assert_eq!(a(2, Some(40.0), None, false), al(Center, Start));
        assert_eq!(a(1, Some(0.0), Some(0.0), true), al(Center, Center));
    }

    #[test]
    fn overlay_area_uses_full_bounds_on_multi_monitor_linux() {
        let bounds = Rect {
            x: 1920.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
        };
        let work = Rect {
            height: 1036.0,
            ..bounds
        };
        let area = overlay_area(bounds, Some(work), true, 3);
        assert_eq!(area, bounds);
        let p = Placement {
            corner: Corner::BottomLeft,
            glide_x: None,
            glide_y: None,
        }
        .position(area, SQUARE);
        assert_eq!(p.y, 1440 - 320);
        assert_eq!(overlay_area(bounds, Some(work), false, 3), work);
        assert_eq!(overlay_area(bounds, Some(work), true, 1), work);
    }
}
