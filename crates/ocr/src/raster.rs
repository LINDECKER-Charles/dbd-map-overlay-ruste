//! Packed RGB8 image and the pixel primitives of `paddleocr`'s `core/image.ts`:
//! non-antialiased bilinear resize, bicubic perspective crop, rotation and
//! NCHW tensor conversion. `image::imageops` is deliberately not used: its
//! filters antialias when downscaling, which changes what the models see.

use crate::geometry::{Point, js_round};

/// Tightly packed RGB8 pixels, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// Per-channel affine normalisation `value * norm - mean * norm`, indexed by
/// the *output* (BGR) channel, as the reference does.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Normalization {
    pub mean: [f64; 3],
    pub norm: [f64; 3],
}

impl RgbImage {
    pub fn new(width: usize, height: usize, data: Vec<u8>) -> Self {
        assert_eq!(
            data.len(),
            width * height * 3,
            "RGB buffer does not match {width}x{height}"
        );
        Self { width, height, data }
    }

    fn pixel(&self, x: usize, y: usize) -> &[u8] {
        let i = (y * self.width + x) * 3;
        &self.data[i..i + 3]
    }

    /// Extends the image to `width × height` with black on the right and bottom.
    pub fn pad_to(&self, width: usize, height: usize) -> Self {
        debug_assert!(width >= self.width && height >= self.height);
        let mut data = vec![0u8; width * height * 3];
        for y in 0..self.height {
            let src = &self.data[y * self.width * 3..(y + 1) * self.width * 3];
            data[y * width * 3..y * width * 3 + src.len()].copy_from_slice(src);
        }
        Self { width, height, data }
    }

    /// Bilinear resize with half-pixel centres and edge clamping, no antialiasing.
    pub fn resize_bilinear(&self, dst_width: usize, dst_height: usize) -> Self {
        let scale_x = self.width as f64 / dst_width as f64;
        let scale_y = self.height as f64 / dst_height as f64;
        let columns: Vec<(usize, usize, f64)> = (0..dst_width).map(|x| source_taps(x, scale_x, self.width)).collect();
        let mut data = Vec::with_capacity(dst_width * dst_height * 3);
        for y in 0..dst_height {
            let (y1, y2, wy) = source_taps(y, scale_y, self.height);
            for &(x1, x2, wx) in &columns {
                let (tl, tr) = (self.pixel(x1, y1), self.pixel(x2, y1));
                let (bl, br) = (self.pixel(x1, y2), self.pixel(x2, y2));
                for c in 0..3 {
                    let top = f64::from(tl[c]) * (1.0 - wx) + f64::from(tr[c]) * wx;
                    let bottom = f64::from(bl[c]) * (1.0 - wx) + f64::from(br[c]) * wx;
                    data.push(to_u8(top * (1.0 - wy) + bottom * wy));
                }
            }
        }
        Self {
            width: dst_width,
            height: dst_height,
            data,
        }
    }

    /// Perspective-warps the quad `[TL, TR, BR, BL]` to an upright rectangle with
    /// bicubic sampling, then turns tall crops (`h / w >= 1.5`) a quarter
    /// counter-clockwise so vertical text reads horizontally.
    pub fn crop_rotated(&self, quad: [Point; 4]) -> Option<Self> {
        let width = (quad[0].distance(quad[1]).floor())
            .max(quad[2].distance(quad[3]).floor())
            .max(1.0) as usize;
        let height = (quad[0].distance(quad[3]).floor())
            .max(quad[1].distance(quad[2]).floor())
            .max(1.0) as usize;
        let (w, h) = (width as f64, height as f64);
        let transform = perspective_transform(
            [
                Point::new(0.0, 0.0),
                Point::new(w, 0.0),
                Point::new(w, h),
                Point::new(0.0, h),
            ],
            quad,
        )?;
        let mut data = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let source = apply_transform(&transform, x as f64, y as f64);
                self.sample_cubic(source, &mut data);
            }
        }
        let crop = Self { width, height, data };
        Some(if h / w >= 1.5 {
            crop.rotate_counter_clockwise()
        } else {
            crop
        })
    }

    fn sample_cubic(&self, at: Point, out: &mut Vec<u8>) {
        let (base_x, base_y) = (at.x.floor(), at.y.floor());
        let (cx, cy) = (cubic_coefficients(at.x - base_x), cubic_coefficients(at.y - base_y));
        let clamp_axis = |base: f64, k: usize, len: usize| -> usize {
            // `base` is integral; the taps sit at base-1 ..= base+2.
            (base + k as f64 - 1.0).clamp(0.0, (len - 1) as f64) as usize
        };
        let rows = [0, 1, 2, 3].map(|k| clamp_axis(base_y, k, self.height));
        let cols = [0, 1, 2, 3].map(|k| clamp_axis(base_x, k, self.width));
        for c in 0..3 {
            let mut value = 0.0;
            for (ky, &sy) in rows.iter().enumerate() {
                for (kx, &sx) in cols.iter().enumerate() {
                    value += f64::from(self.pixel(sx, sy)[c]) * cx[kx] * cy[ky];
                }
            }
            out.push(to_u8(value));
        }
    }

    pub fn rotate_counter_clockwise(&self) -> Self {
        let (width, height) = (self.height, self.width);
        let mut data = Vec::with_capacity(self.data.len());
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(self.pixel(self.width - 1 - y, x));
            }
        }
        Self { width, height, data }
    }

    /// Planar `[3, height, row_width]` tensor in BGR order; columns past the
    /// image width stay `0.0` (the recognition right-padding).
    pub fn to_bgr_tensor(&self, normalization: Normalization, row_width: usize) -> Vec<f32> {
        debug_assert!(row_width >= self.width);
        let plane = self.height * row_width;
        let mut tensor = vec![0.0f32; 3 * plane];
        let Normalization { mean, norm } = normalization;
        for y in 0..self.height {
            for x in 0..self.width {
                let px = self.pixel(x, y);
                let at = y * row_width + x;
                for c in 0..3 {
                    tensor[c * plane + at] = (f64::from(px[2 - c]) * norm[c] - mean[c] * norm[c]) as f32;
                }
            }
        }
        tensor
    }
}

/// Source taps and weight for one destination coordinate of the bilinear resize.
fn source_taps(dst: usize, scale: f64, src_len: usize) -> (usize, usize, f64) {
    let source = (dst as f64 + 0.5) * scale - 0.5;
    let floor = source.floor();
    let last = src_len - 1;
    let (first, weight) = if floor < 0.0 {
        (0, 0.0)
    } else if floor >= last as f64 {
        (last, 0.0)
    } else {
        (floor as usize, source - floor)
    };
    (first, (first + 1).min(last), weight)
}

fn to_u8(v: f64) -> u8 {
    js_round(v.clamp(0.0, 255.0)) as u8
}

/// Keys cubic convolution kernel with `a = -0.75` (`OpenCV`'s `INTER_CUBIC`).
fn cubic_coefficients(t: f64) -> [f64; 4] {
    const A: f64 = -0.75;
    let x1 = t + 1.0;
    let x2 = 1.0 - t;
    let c0 = ((A * x1 - 5.0 * A) * x1 + 8.0 * A) * x1 - 4.0 * A;
    let c1 = ((A + 2.0) * t - (A + 3.0)) * t * t + 1.0;
    let c2 = ((A + 2.0) * x2 - (A + 3.0)) * x2 * x2 + 1.0;
    [c0, c1, c2, 1.0 - c0 - c1 - c2]
}

type Homography = [f64; 9];

/// Homography mapping `source[i]` onto `target[i]`; `None` for degenerate quads.
fn perspective_transform(source: [Point; 4], target: [Point; 4]) -> Option<Homography> {
    let mut rows = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let (s, d) = (source[i], target[i]);
        rows[2 * i] = [s.x, s.y, 1.0, 0.0, 0.0, 0.0, -s.x * d.x, -s.y * d.x, d.x];
        rows[2 * i + 1] = [0.0, 0.0, 0.0, s.x, s.y, 1.0, -s.x * d.y, -s.y * d.y, d.y];
    }
    // Gauss-Jordan elimination with partial pivoting on the augmented 8x9 system.
    for col in 0..8 {
        let mut pivot = col;
        for row in col + 1..8 {
            if rows[row][col].abs() > rows[pivot][col].abs() {
                pivot = row;
            }
        }
        if rows[pivot][col].abs() < f64::EPSILON {
            return None;
        }
        rows.swap(col, pivot);
        let pivot_value = rows[col][col];
        for value in &mut rows[col][col..] {
            *value /= pivot_value;
        }
        let pivot_row = rows[col];
        for (index, row) in rows.iter_mut().enumerate() {
            if index == col {
                continue;
            }
            let factor = row[col];
            for (value, pivot) in row[col..].iter_mut().zip(&pivot_row[col..]) {
                *value -= factor * pivot;
            }
        }
    }
    let c = rows.map(|row| row[8]);
    Some([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], 1.0])
}

fn apply_transform(m: &Homography, x: f64, y: f64) -> Point {
    let denominator = m[6] * x + m[7] * y + m[8];
    if denominator.abs() < f64::EPSILON {
        return Point::default();
    }
    Point::new(
        (m[0] * x + m[1] * y + m[2]) / denominator,
        (m[3] * x + m[4] * y + m[5]) / denominator,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: usize, height: usize) -> RgbImage {
        let data = (0..width * height)
            .flat_map(|i| [(i % 256) as u8, (i * 7 % 256) as u8, 128])
            .collect();
        RgbImage::new(width, height, data)
    }

    #[test]
    fn resizing_to_the_same_size_is_the_identity() {
        let img = gradient(7, 5);
        assert_eq!(img.resize_bilinear(7, 5), img);
    }

    #[test]
    fn downscaling_by_two_averages_pixel_pairs_without_antialiasing() {
        // 4x1 -> 2x1: source x = 0.5 and 2.5, i.e. the mean of each pair.
        let img = RgbImage::new(4, 1, vec![0, 0, 0, 100, 100, 100, 200, 200, 200, 255, 255, 255]);
        let out = img.resize_bilinear(2, 1);
        assert_eq!(out.data, vec![50, 50, 50, 228, 228, 228]);
    }

    #[test]
    fn upscaling_clamps_at_the_edges() {
        let img = RgbImage::new(2, 1, vec![0, 0, 0, 200, 200, 200]);
        let out = img.resize_bilinear(4, 1);
        // Source x: -0.25 (clamped), 0.25, 0.75, 1.25 (clamped to the last column).
        assert_eq!(
            out.data.chunks(3).map(|p| p[0]).collect::<Vec<_>>(),
            vec![0, 50, 150, 200]
        );
    }

    #[test]
    fn an_axis_aligned_crop_copies_the_pixels() {
        let img = gradient(10, 8);
        let quad = [
            Point::new(2.0, 1.0),
            Point::new(7.0, 1.0),
            Point::new(7.0, 4.0),
            Point::new(2.0, 4.0),
        ];
        let crop = img.crop_rotated(quad).unwrap();
        assert_eq!((crop.width, crop.height), (5, 3));
        for y in 0..3 {
            for x in 0..5 {
                assert_eq!(crop.pixel(x, y), img.pixel(x + 2, y + 1));
            }
        }
    }

    #[test]
    fn tall_crops_are_turned_counter_clockwise() {
        let img = gradient(10, 10);
        let quad = [
            Point::new(0.0, 0.0),
            Point::new(2.0, 0.0),
            Point::new(2.0, 6.0),
            Point::new(0.0, 6.0),
        ];
        let crop = img.crop_rotated(quad).unwrap();
        assert_eq!((crop.width, crop.height), (6, 2));
        // dst(x, y) = src(w - 1 - y, x) of the 2x6 upright crop.
        assert_eq!(crop.pixel(0, 0), img.pixel(1, 0));
        assert_eq!(crop.pixel(5, 1), img.pixel(0, 5));
    }

    #[test]
    fn a_degenerate_quad_cannot_be_cropped() {
        let img = gradient(4, 4);
        assert!(img.crop_rotated([Point::new(1.0, 1.0); 4]).is_none());
    }

    #[test]
    fn tensor_is_planar_bgr_with_per_output_channel_normalisation_and_zero_padding() {
        let img = RgbImage::new(1, 1, vec![10, 20, 30]);
        let normalization = Normalization {
            mean: [1.0, 2.0, 3.0],
            norm: [1.0, 10.0, 100.0],
        };
        let t = img.to_bgr_tensor(normalization, 2);
        // Channel 0 is blue (30) with mean[0]/norm[0], and so on; column 1 is padding.
        assert_eq!(t, vec![29.0, 0.0, 180.0, 0.0, 700.0, 0.0]);
    }

    #[test]
    fn padding_adds_black_on_the_right_and_bottom() {
        let img = RgbImage::new(1, 1, vec![9, 9, 9]);
        let padded = img.pad_to(2, 2);
        assert_eq!(padded.data, vec![9, 9, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
