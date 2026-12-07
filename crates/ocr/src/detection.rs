//! DB text detection: input sizing and normalisation, then score-map
//! post-processing into quadrilateral text boxes (`text-detection/*`).

use crate::geometry::{
    Point, box_score_fast, find_contours, js_round, mini_box, offset_closed_polygon_round, order_points_clockwise,
    polygon_area, polygon_perimeter,
};
use crate::raster::{Normalization, RgbImage};
use crate::result::TextBox;

/// `limit_side_len` with `limit_type: max`: the long side is brought down to it, never up.
const MAX_SIDE_LENGTH: f64 = 960.0;
const MAX_SIDE_LIMIT: f64 = 4000.0;
const TEXT_PIXEL_THRESHOLD: f64 = 0.3;
const BOX_SCORE_THRESHOLD: f64 = 0.6;
const MAX_CANDIDATES: usize = 1000;
const UNCLIP_RATIO: f64 = 1.5;
const MIN_COMPONENT_AREA: usize = 20;
const DB_MIN_SIZE: f64 = 3.0;

/// `ImageNet` mean/std in the reference's form: `mean * 255` and `1 / std / 255`.
const NORMALIZATION: Normalization = Normalization {
    mean: [0.485 * 255.0, 0.456 * 255.0, 0.406 * 255.0],
    norm: [1.0 / 0.229 / 255.0, 1.0 / 0.224 / 255.0, 1.0 / 0.225 / 255.0],
};

/// Geometry of the detection input for one source image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ResizeParams {
    pub src_width: usize,
    pub src_height: usize,
    /// The source after padding tiny images up to 32 px.
    pub padded_width: usize,
    pub padded_height: usize,
    pub dst_width: usize,
    pub dst_height: usize,
    pub scale_width: f64,
    pub scale_height: f64,
}

/// Sizes the detection input. `fixed` is the model's static `(height, width)`
/// input when it has one; the PP-OCRv5 detector is fully dynamic.
pub(crate) fn resize_params(src_width: usize, src_height: usize, fixed: Option<(usize, usize)>) -> ResizeParams {
    let tiny = src_width + src_height < 64;
    let padded_width = if tiny { src_width.max(32) } else { src_width };
    let padded_height = if tiny { src_height.max(32) } else { src_height };
    let (pw, ph) = (padded_width as f64, padded_height as f64);

    let (dst_width, dst_height) = if let Some((height, width)) = fixed {
        (width, height)
    } else {
        let long_side = pw.max(ph);
        let ratio = if long_side > MAX_SIDE_LENGTH {
            MAX_SIDE_LENGTH / long_side
        } else {
            1.0
        };
        let mut w = js_round(pw * ratio);
        let mut h = js_round(ph * ratio);
        let resized_long = w.max(h);
        if resized_long > MAX_SIDE_LIMIT {
            let limit_ratio = MAX_SIDE_LIMIT / resized_long;
            w = js_round(w * limit_ratio);
            h = js_round(h * limit_ratio);
        }
        (multiple_of_32(w), multiple_of_32(h))
    };
    ResizeParams {
        src_width,
        src_height,
        padded_width,
        padded_height,
        dst_width,
        dst_height,
        scale_width: dst_width as f64 / pw,
        scale_height: dst_height as f64 / ph,
    }
}

/// Nearest multiple of 32, at least 32. A zero side (an image hundreds of times
/// longer than wide) is lifted to 32 too, where the reference would feed the
/// runtime an empty tensor.
fn multiple_of_32(side: f64) -> usize {
    let side = side as usize;
    if side.is_multiple_of(32) && side > 0 {
        side
    } else {
        ((js_round(side as f64 / 32.0) as usize) * 32).max(32)
    }
}

/// Resized, normalised `[1, 3, dst_height, dst_width]` input tensor data.
pub(crate) fn preprocess(image: &RgbImage, params: &ResizeParams) -> Vec<f32> {
    let resized = if (image.width, image.height) == (params.padded_width, params.padded_height) {
        image.resize_bilinear(params.dst_width, params.dst_height)
    } else {
        image
            .pad_to(params.padded_width, params.padded_height)
            .resize_bilinear(params.dst_width, params.dst_height)
    };
    resized.to_bgr_tensor(NORMALIZATION, params.dst_width)
}

/// Turns the first channel of the DB probability map into text boxes in
/// source-image pixels, in contour scan order.
pub(crate) fn postprocess(score_map: &[f32], params: &ResizeParams) -> Vec<TextBox> {
    let (width, height) = (params.dst_width, params.dst_height);
    let score_map = &score_map[..width * height];
    let bitmap: Vec<bool> = score_map.iter().map(|&p| f64::from(p) > TEXT_PIXEL_THRESHOLD).collect();
    find_contours(&bitmap, width, height, MIN_COMPONENT_AREA)
        .into_iter()
        .take(MAX_CANDIDATES)
        .filter_map(|contour| quad_box(&contour, score_map, params))
        .collect()
}

fn quad_box(contour: &[Point], score_map: &[f32], params: &ResizeParams) -> Option<TextBox> {
    let candidate = mini_box(contour)?;
    if candidate.short_side < DB_MIN_SIZE {
        return None;
    }
    if box_score_fast(score_map, params.dst_width, params.dst_height, &candidate.points) < BOX_SCORE_THRESHOLD {
        return None;
    }
    let expanded = mini_box(&unclip(&candidate.points))?;
    if expanded.short_side < DB_MIN_SIZE + 2.0 {
        return None;
    }
    let original = expanded
        .points
        .map(|p| Point::new(p.x / params.scale_width, p.y / params.scale_height));
    to_text_box(order_points_clockwise(original), params.src_width, params.src_height)
}

/// Grows the box by `area * ratio / perimeter` (the DB "unclip").
fn unclip(points: &[Point]) -> Vec<Point> {
    let area = polygon_area(points).abs();
    let perimeter = polygon_perimeter(points);
    if area <= 0.0 || perimeter <= 0.0 {
        return points.to_vec();
    }
    offset_closed_polygon_round(points, area * UNCLIP_RATIO / perimeter)
}

/// Rounds and clamps the corners into the source image and derives the bounding box.
fn to_text_box(points: [Point; 4], image_width: usize, image_height: usize) -> Option<TextBox> {
    let max_x = image_width.saturating_sub(1) as f64;
    let max_y = image_height.saturating_sub(1) as f64;
    let points = points.map(|p| Point::new(js_round(p.x).clamp(0.0, max_x), js_round(p.y).clamp(0.0, max_y)));
    let side_ok = |a: Point, b: Point| a.distance(b).trunc() > DB_MIN_SIZE;
    if !(side_ok(points[0], points[1]) && side_ok(points[0], points[3])) {
        return None;
    }
    let left = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min).floor();
    let right = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max).ceil();
    let top = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min).floor();
    let bottom = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max).ceil();
    let width = (image_width as f64 - left).min(right - left);
    let height = (image_height as f64 - top).min(bottom - top);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(TextBox {
        x: left as u32,
        y: top as u32,
        width: width as u32,
        height: height as u32,
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dims(w: usize, h: usize) -> (usize, usize, usize, usize) {
        let p = resize_params(w, h, None);
        (p.padded_width, p.padded_height, p.dst_width, p.dst_height)
    }

    #[test]
    fn detection_input_sizes_follow_limit_type_max_and_multiples_of_32() {
        assert_eq!(dims(1728, 648), (1728, 648, 960, 352));
        assert_eq!(dims(1632, 324), (1632, 324, 960, 192));
        assert_eq!(dims(1920, 432), (1920, 432, 960, 224));
        assert_eq!(dims(342, 77), (342, 77, 352, 64));
        assert_eq!(dims(480, 324), (480, 324, 480, 320));
        assert_eq!(dims(7, 5), (32, 32, 32, 32));
        assert_eq!(dims(1000, 100), (1000, 100, 960, 96));
    }

    #[test]
    fn scales_are_relative_to_the_padded_source() {
        let p = resize_params(342, 77, None);
        assert!((p.scale_width - 352.0 / 342.0).abs() < 1e-12);
        assert!((p.scale_height - 64.0 / 77.0).abs() < 1e-12);
        let tiny = resize_params(7, 5, None);
        assert!((tiny.scale_width - 1.0).abs() < 1e-12 && (tiny.scale_height - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_fixed_model_input_overrides_the_sizing() {
        let p = resize_params(100, 50, Some((64, 128)));
        assert_eq!((p.dst_width, p.dst_height), (128, 64));
    }

    #[test]
    fn a_solid_text_blob_becomes_one_expanded_box_in_source_pixels() {
        // 64x32 map at scale 1 with a 30x8 confident region.
        let params = resize_params(64, 32, None);
        assert_eq!((params.dst_width, params.dst_height), (64, 32));
        let mut map = vec![0.0f32; 64 * 32];
        for y in 10..18 {
            for x in 10..40 {
                map[y * 64 + x] = 0.9;
            }
        }
        let boxes = postprocess(&map, &params);
        assert_eq!(boxes.len(), 1);
        let b = boxes[0];
        // Unclip distance = 30*8*1.5 / 76 ≈ 4.7 px on each side.
        assert!(b.x <= 6 && b.y <= 6, "{b:?}");
        assert!(b.x + b.width >= 44 && b.y + b.height >= 22, "{b:?}");
    }

    #[test]
    fn low_confidence_regions_are_rejected() {
        let params = resize_params(64, 32, None);
        let mut map = vec![0.0f32; 64 * 32];
        for y in 10..18 {
            for x in 10..40 {
                map[y * 64 + x] = 0.5;
            }
        }
        assert!(
            postprocess(&map, &params).is_empty(),
            "above the pixel threshold but under the box threshold"
        );
    }
}
