//! Polygon measures and the DB "fast" box score.

use super::Point;

/// Signed shoelace area (positive for clockwise vertices in image space).
pub(crate) fn polygon_area(points: &[Point]) -> f64 {
    let n = points.len();
    let mut area = 0.0;
    for (i, current) in points.iter().enumerate() {
        let next = points[(i + 1) % n];
        area += current.x * next.y - next.x * current.y;
    }
    area / 2.0
}

pub(crate) fn polygon_perimeter(points: &[Point]) -> f64 {
    let n = points.len();
    points
        .iter()
        .enumerate()
        .map(|(i, &current)| current.distance(points[(i + 1) % n]))
        .sum()
}

/// Mean of `score_map` over the pixels inside `points` (edges included), on
/// the polygon's bounding box clipped to the map. `0.0` when no pixel qualifies.
pub(crate) fn box_score_fast(score_map: &[f32], width: usize, height: usize, points: &[Point]) -> f64 {
    let fold = |init: f64, f: fn(f64, f64) -> f64, axis: fn(&Point) -> f64| points.iter().map(axis).fold(init, f);
    let min_x = fold(f64::INFINITY, f64::min, |p| p.x).floor().max(0.0);
    let max_x = fold(f64::NEG_INFINITY, f64::max, |p| p.x)
        .ceil()
        .min(width as f64 - 1.0);
    let min_y = fold(f64::INFINITY, f64::min, |p| p.y).floor().max(0.0);
    let max_y = fold(f64::NEG_INFINITY, f64::max, |p| p.y)
        .ceil()
        .min(height as f64 - 1.0);
    if max_x < min_x || max_y < min_y {
        return 0.0;
    }
    let local: Vec<Point> = points
        .iter()
        .map(|p| Point::new((p.x - min_x).trunc(), (p.y - min_y).trunc()))
        .collect();
    let (x0, x1, y0, y1) = (min_x as usize, max_x as usize, min_y as usize, max_y as usize);

    let mut sum = 0.0;
    let mut count = 0u64;
    for y in y0..=y1 {
        for x in x0..=x1 {
            if point_in_polygon_inclusive(Point::new((x - x0) as f64, (y - y0) as f64), &local) {
                sum += f64::from(score_map[y * width + x]);
                count += 1;
            }
        }
    }
    if count > 0 { sum / count as f64 } else { 0.0 }
}

/// Even-odd ray casting; a point on an edge (within `1e-6`) is inside.
fn point_in_polygon_inclusive(point: Point, polygon: &[Point]) -> bool {
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &current in polygon {
        if on_segment(point, previous, current) {
            return true;
        }
        let crosses = (current.y > point.y) != (previous.y > point.y)
            && point.x < (previous.x - current.x) * (point.y - current.y) / (previous.y - current.y) + current.x;
        if crosses {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn on_segment(point: Point, start: Point, end: Point) -> bool {
    let area = (end.x - start.x) * (point.y - start.y) - (end.y - start.y) * (point.x - start.x);
    area.abs() <= 1e-6
        && point.x >= start.x.min(end.x) - 1e-6
        && point.x <= start.x.max(end.x) + 1e-6
        && point.y >= start.y.min(end.y) - 1e-6
        && point.y <= start.y.max(end.y) + 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_and_perimeter_of_a_rectangle() {
        let r = [
            Point::new(0.0, 0.0),
            Point::new(4.0, 0.0),
            Point::new(4.0, 3.0),
            Point::new(0.0, 3.0),
        ];
        assert!((polygon_area(&r) - 12.0).abs() < 1e-12);
        assert!((polygon_perimeter(&r) - 14.0).abs() < 1e-12);
    }

    #[test]
    fn box_score_averages_the_pixels_inside_the_quad_edges_included() {
        let (w, h) = (6, 4);
        let mut map = vec![0.0f32; w * h];
        for y in 1..=2 {
            for x in 1..=3 {
                map[y * w + x] = 1.0;
            }
        }
        let quad = [
            Point::new(1.0, 1.0),
            Point::new(3.0, 1.0),
            Point::new(3.0, 2.0),
            Point::new(1.0, 2.0),
        ];
        assert!((box_score_fast(&map, w, h, &quad) - 1.0).abs() < 1e-12);
        let wider = [
            Point::new(0.0, 0.0),
            Point::new(5.0, 0.0),
            Point::new(5.0, 3.0),
            Point::new(0.0, 3.0),
        ];
        assert!((box_score_fast(&map, w, h, &wider) - 6.0 / 24.0).abs() < 1e-12);
    }
}
