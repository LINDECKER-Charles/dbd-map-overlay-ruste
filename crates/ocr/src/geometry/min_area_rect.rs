//! Minimum-area bounding rectangle by brute-force rotating calipers over the
//! convex hull (`getMiniBox`, `convexHull`, `orderPointsClockwise`).

use std::cmp::Ordering;

use super::{Point, same_point};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MiniBox {
    /// `[top-left, top-right, bottom-right, bottom-left]`.
    pub points: [Point; 4],
    pub short_side: f64,
}

/// The JavaScript comparator `a - b` under a stable sort; NaN never occurs here.
fn cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn cross(origin: Point, a: Point, b: Point) -> f64 {
    (a.x - origin.x) * (b.y - origin.y) - (a.y - origin.y) * (b.x - origin.x)
}

/// Andrew's monotone chain; collinear points are dropped (`cross <= 0`).
fn convex_hull(points: &[Point]) -> Vec<Point> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| cmp(a.x, b.x).then_with(|| cmp(a.y, b.y)));
    sorted.dedup_by(|current, previous| same_point(*current, *previous));
    if sorted.len() <= 1 {
        return sorted;
    }
    let half = |iter: &mut dyn Iterator<Item = Point>| {
        let mut chain: Vec<Point> = Vec::new();
        for point in iter {
            while chain.len() >= 2 && cross(chain[chain.len() - 2], chain[chain.len() - 1], point) <= 0.0 {
                chain.pop();
            }
            chain.push(point);
        }
        chain.pop();
        chain
    };
    let mut hull = half(&mut sorted.iter().copied());
    hull.extend(half(&mut sorted.iter().rev().copied()));
    hull
}

fn rotate(point: Point, angle: f64) -> Point {
    let (sin, cos) = (angle.sin(), angle.cos());
    Point::new(point.x * cos - point.y * sin, point.x * sin + point.y * cos)
}

/// Minimum-area rectangle enclosing `points`, or `None` for degenerate input.
pub(crate) fn mini_box(points: &[Point]) -> Option<MiniBox> {
    if points.len() < 3 {
        return None;
    }
    let hull = convex_hull(points);
    if hull.len() < 3 {
        return None;
    }
    let mut best: Option<MiniBox> = None;
    let mut best_area = f64::INFINITY;
    for (i, &current) in hull.iter().enumerate() {
        let next = hull[(i + 1) % hull.len()];
        let angle = (next.y - current.y).atan2(next.x - current.x);
        let (cos, sin) = ((-angle).cos(), (-angle).sin());
        let (mut min_x, mut max_x, mut min_y, mut max_y) =
            (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for point in &hull {
            let rx = point.x * cos - point.y * sin;
            let ry = point.x * sin + point.y * cos;
            min_x = min_x.min(rx);
            max_x = max_x.max(rx);
            min_y = min_y.min(ry);
            max_y = max_y.max(ry);
        }
        let (width, height) = (max_x - min_x, max_y - min_y);
        let area = width * height;
        if area >= best_area {
            continue;
        }
        let corners = [
            Point::new(min_x, min_y),
            Point::new(max_x, min_y),
            Point::new(max_x, max_y),
            Point::new(min_x, max_y),
        ]
        .map(|corner| rotate(corner, angle));
        best = Some(MiniBox {
            points: order_points_clockwise(corners),
            short_side: width.min(height),
        });
        best_area = area;
    }
    best
}

/// Orders four corners as `[top-left, top-right, bottom-right, bottom-left]`
/// from a stable sort on `x`, the reference's tie-breaking included.
pub(crate) fn order_points_clockwise(points: [Point; 4]) -> [Point; 4] {
    let mut sorted = points;
    sorted.sort_by(|a, b| cmp(a.x, b.x));
    let [left_a, left_b, right_a, right_b] = sorted;
    let (top_left, bottom_left) = if left_b.y > left_a.y {
        (left_a, left_b)
    } else {
        (left_b, left_a)
    };
    let (top_right, bottom_right) = if right_b.y > right_a.y {
        (right_a, right_b)
    } else {
        (right_b, right_a)
    };
    [top_left, top_right, bottom_right, bottom_left]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn hull_drops_interior_and_collinear_points() {
        let hull = convex_hull(&[
            p(0.0, 0.0),
            p(2.0, 0.0),
            p(4.0, 0.0),
            p(4.0, 2.0),
            p(2.0, 1.0),
            p(0.0, 2.0),
            p(0.0, 2.0),
        ]);
        assert_eq!(hull, vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 2.0), p(0.0, 2.0)]);
    }

    #[test]
    fn axis_aligned_rectangle_is_its_own_mini_box() {
        let mb = mini_box(&[p(1.0, 1.0), p(9.0, 1.0), p(9.0, 4.0), p(1.0, 4.0), p(5.0, 2.0)]).unwrap();
        assert!((mb.short_side - 3.0).abs() < 1e-9);
        let expected = [p(1.0, 1.0), p(9.0, 1.0), p(9.0, 4.0), p(1.0, 4.0)];
        for (got, want) in mb.points.iter().zip(expected) {
            assert!(got.distance(want) < 1e-9, "{got:?} != {want:?}");
        }
    }

    #[test]
    fn rotated_square_keeps_its_orientation() {
        let mb = mini_box(&[p(5.0, 0.0), p(10.0, 5.0), p(5.0, 10.0), p(0.0, 5.0)]).unwrap();
        assert!((mb.short_side - 50f64.sqrt()).abs() < 1e-9);
    }

    #[test]
    fn degenerate_input_has_no_box() {
        assert!(mini_box(&[p(0.0, 0.0), p(1.0, 1.0)]).is_none());
        assert!(mini_box(&[p(0.0, 0.0), p(1.0, 1.0), p(2.0, 2.0)]).is_none());
    }

    #[test]
    fn corners_are_ordered_from_the_top_left() {
        let ordered = order_points_clockwise([p(10.0, 10.0), p(0.0, 0.0), p(0.0, 10.0), p(10.0, 0.0)]);
        assert_eq!(ordered, [p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0), p(0.0, 10.0)]);
    }
}
