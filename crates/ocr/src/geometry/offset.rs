//! Round-join outward offset of a closed polygon: the subset of Clipper2's
//! `ClipperOffset` (Angus Johnson, Boost Software License 1.0) that
//! `paddleocr` ports in `core/geometry/clipper-offset.ts`. Every emitted vertex
//! is rounded to an integer, as Clipper works on integer coordinates.

use std::f64::consts::PI;

use super::{Point, js_round, same_point};

const TOLERANCE: f64 = 1e-12;
const ARC_TOLERANCE_RATIO: f64 = 0.002;

/// Offsets `points` by `distance` (positive grows the polygon) with round joins.
pub(crate) fn offset_closed_polygon_round(points: &[Point], distance: f64) -> Vec<Point> {
    let mut path = points.to_vec();
    if path.len() >= 2 && same_point(path[0], path[path.len() - 1]) {
        path.pop();
    }
    if path.len() < 3 || !distance.is_finite() || distance.abs() < 0.5 {
        return path;
    }
    let area = signed_area(&path);
    if area.abs() <= TOLERANCE {
        return Vec::new();
    }
    let delta = if area < 0.0 { -distance } else { distance };
    let abs_delta = delta.abs();
    if abs_delta <= TOLERANCE {
        return path;
    }

    let normals: Vec<Point> = (0..path.len())
        .map(|i| unit_normal(path[i], path[(i + 1) % path.len()]))
        .collect();
    let arc_tolerance = abs_delta * ARC_TOLERANCE_RATIO;
    let steps_per_360 = (PI / (1.0 - arc_tolerance / abs_delta).acos()).min(abs_delta * PI);
    let step = Step {
        sin: (2.0 * PI / steps_per_360).sin() * if delta < 0.0 { -1.0 } else { 1.0 },
        cos: (2.0 * PI / steps_per_360).cos(),
        per_radian: steps_per_360 / (2.0 * PI),
    };

    let mut out = Vec::new();
    let mut k = path.len() - 1;
    for j in 0..path.len() {
        offset_point(&path, &normals, j, k, delta, step, &mut out);
        k = j;
    }
    trim_collinear(dedupe_adjacent(out))
}

#[derive(Clone, Copy)]
struct Step {
    sin: f64,
    cos: f64,
    per_radian: f64,
}

fn offset_point(path: &[Point], normals: &[Point], j: usize, k: usize, delta: f64, step: Step, out: &mut Vec<Point>) {
    if same_point(path[j], path[k]) {
        return;
    }
    let sin_a = cross(normals[j], normals[k]).clamp(-1.0, 1.0);
    let cos_a = dot(normals[j], normals[k]);
    if cos_a > -0.999 && sin_a * delta < 0.0 {
        let next = (j + 1) % path.len();
        let join = line_intersection(
            perpendicular(path[k], normals[k], delta),
            perpendicular(path[j], normals[k], delta),
            perpendicular(path[j], normals[j], delta),
            perpendicular(path[next], normals[j], delta),
        )
        .unwrap_or_else(|| perpendicular(path[j], normals[j], delta));
        push_rounded(out, join);
        return;
    }

    let origin = path[j];
    let mut offset = Point::new(normals[k].x * delta, normals[k].y * delta);
    push_rounded(out, Point::new(origin.x + offset.x, origin.y + offset.y));
    let steps = (step.per_radian * sin_a.atan2(cos_a).abs()).ceil();
    let mut i = 1.0;
    while i < steps {
        offset = Point::new(
            offset.x * step.cos - step.sin * offset.y,
            offset.x * step.sin + offset.y * step.cos,
        );
        push_rounded(out, Point::new(origin.x + offset.x, origin.y + offset.y));
        i += 1.0;
    }
    push_rounded(out, perpendicular(origin, normals[j], delta));
}

fn unit_normal(a: Point, b: Point) -> Point {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx.hypot(dy);
    if length <= TOLERANCE {
        Point::default()
    } else {
        Point::new(dy / length, -dx / length)
    }
}

fn perpendicular(point: Point, normal: Point, delta: f64) -> Point {
    Point::new(point.x + normal.x * delta, point.y + normal.y * delta)
}

fn push_rounded(out: &mut Vec<Point>, point: Point) {
    out.push(Point::new(js_round(point.x), js_round(point.y)));
}

fn dedupe_adjacent(points: Vec<Point>) -> Vec<Point> {
    let mut deduped: Vec<Point> = Vec::with_capacity(points.len());
    for point in points {
        if deduped.last().is_some_and(|&last| same_point(last, point)) {
            continue;
        }
        deduped.push(point);
    }
    if deduped.len() >= 2 && same_point(deduped[0], deduped[deduped.len() - 1]) {
        deduped.pop();
    }
    deduped
}

/// Drops every vertex lying on the segment between its (original) neighbours.
fn trim_collinear(points: Vec<Point>) -> Vec<Point> {
    let n = points.len();
    if n < 3 {
        return points;
    }
    (0..n)
        .filter(|&i| !on_segment(points[i], points[(i + n - 1) % n], points[(i + 1) % n]))
        .map(|i| points[i])
        .collect()
}

fn on_segment(point: Point, start: Point, end: Point) -> bool {
    let area = (end.x - start.x) * (point.y - start.y) - (end.y - start.y) * (point.x - start.x);
    area.abs() <= 1e-9
        && point.x >= start.x.min(end.x)
        && point.x <= start.x.max(end.x)
        && point.y >= start.y.min(end.y)
        && point.y <= start.y.max(end.y)
}

fn line_intersection(a1: Point, a2: Point, b1: Point, b2: Point) -> Option<Point> {
    let (dax, day) = (a2.x - a1.x, a2.y - a1.y);
    let (dbx, dby) = (b2.x - b1.x, b2.y - b1.y);
    let denominator = dax * dby - day * dbx;
    if denominator.abs() < TOLERANCE {
        return None;
    }
    let t = ((b1.x - a1.x) * dby - (b1.y - a1.y) * dbx) / denominator;
    Some(Point::new(a1.x + t * dax, a1.y + t * day))
}

fn dot(a: Point, b: Point) -> f64 {
    a.x * b.x + a.y * b.y
}

fn cross(a: Point, b: Point) -> f64 {
    a.y * b.x - b.y * a.x
}

fn signed_area(points: &[Point]) -> f64 {
    super::polygon_area(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
        vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ]
    }

    #[test]
    fn small_distances_leave_the_polygon_unchanged() {
        let square = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!(offset_closed_polygon_round(&square, 0.4), square);
    }

    #[test]
    fn a_rectangle_grows_by_the_distance_with_rounded_corners() {
        let out = offset_closed_polygon_round(&rect(10.0, 10.0, 50.0, 20.0), 3.0);
        let min_x = out.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let max_x = out.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        let min_y = out.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let max_y = out.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        assert_eq!((min_x, max_x, min_y, max_y), (7.0, 53.0, 7.0, 23.0));
        assert!(out.len() > 8, "corners are arcs, not mitres");
        assert!(
            out.iter().all(|p| p.x.fract() == 0.0 && p.y.fract() == 0.0),
            "Clipper emits integer vertices"
        );
    }

    #[test]
    fn a_zero_area_polygon_vanishes() {
        let flat = vec![Point::new(0.0, 0.0), Point::new(5.0, 0.0), Point::new(10.0, 0.0)];
        assert_eq!(offset_closed_polygon_round(&flat, 2.0).len(), 0);
    }
}
