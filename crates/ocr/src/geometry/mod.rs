//! Planar geometry of the DB post-processing, ported from `paddleocr@1.2.0`
//! (`core/geometry/*`, `text-detection/postprocess.ts`). Arithmetic is kept in
//! `f64` with the same operation order as the JavaScript so box coordinates,
//! which are rounded and truncated downstream, come out identical.

mod contours;
mod min_area_rect;
mod offset;
mod polygon;

pub(crate) use contours::find_contours;
pub(crate) use min_area_rect::{mini_box, order_points_clockwise};
pub(crate) use offset::offset_closed_polygon_round;
pub(crate) use polygon::{box_score_fast, polygon_area, polygon_perimeter};

/// A point in pixel space (`y` grows downwards).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub(crate) fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Exact coordinate equality, the reference's `===` on numbers: `-0.0 == 0.0`
/// and no tolerance. The geometry relies on it to drop duplicate vertices.
#[allow(clippy::float_cmp)]
pub(crate) fn same_point(a: Point, b: Point) -> bool {
    a.x == b.x && a.y == b.y
}

/// JavaScript `Math.round`: halves round towards positive infinity, including
/// for negative values (`-2.5 → -2`), unlike [`f64::round`].
pub(crate) fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}
