//! Loading-bar heuristic (upstream `screen-state.js`), pixels only, no OCR.
//!
//! A real loading bar, whatever an event reskins it to, fills a bounded slice
//! of the scan width, is isolated against an otherwise empty background and
//! holds as a plateau over several rows. Text lines in the same band (DBD boot
//! tips) pass the first two checks but are brightness spikes, not plateaus.

use std::sync::LazyLock;

use crate::frame::{RgbaFrame, js_round};

pub const BAR_SCAN_Y_START_FRAC: f64 = 0.75;
pub const BAR_SCAN_X_START_FRAC: f64 = 0.15;
pub const BAR_SCAN_X_END_FRAC: f64 = 0.85;
/// Grey level (0-255) strictly above which a pixel counts as bar fill.
pub const BAR_BRIGHT_PIXEL_THRESHOLD: u8 = 40;
/// Thinnest real bar observed: 0.29 of the scan width.
pub const BAR_MIN_FILL_FRAC: f64 = 0.20;
/// Widest real bar observed: 0.50; menu dividers and HUD rows run 0.72-1.00.
pub const BAR_MAX_FILL_FRAC: f64 = 0.60;
pub const BAR_MIN_ISOLATION_CONTRAST: f64 = 0.18;
/// Isolation sampling distance and thickness, as fractions of the frame height.
pub const ISOLATION_OFFSET_FRAC: f64 = 0.015;
pub const ISOLATION_BAND_FRAC: f64 = 0.004;
/// Loose on purpose: compressed captures add per-row noise inside real bars.
/// Still separated every real bar (0.65-1.5 % of the height) from text (< 0.4 %).
pub const PLATEAU_STABILITY_RATIO: f64 = 0.6;
pub const PLATEAU_MIN_HEIGHT_FRAC: f64 = 0.005;

/// Why a scan accepted or rejected the brightest row of the band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarVerdict {
    Bar,
    /// Peak fill below [`BAR_MIN_FILL_FRAC`] or above [`BAR_MAX_FILL_FRAC`].
    FillOutOfRange,
    /// The rows around the peak are nearly as bright: busy UI, not a bar.
    NotIsolated,
    /// The peak does not hold over enough rows: a text line, not a bar.
    NoPlateau,
}

/// Measurements of one scan, for diagnostics; [`BarScan::verdict`] is the answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarScan {
    /// Brightest row, counted from the top of the scan band.
    pub peak_row: usize,
    /// Bright-pixel fraction of the brightest row (first one on ties).
    pub peak: f64,
    /// Mean fraction of the rows sampled around the peak (0 when none).
    pub avg_nearby: f64,
    pub plateau_rows: usize,
    pub min_plateau_rows: usize,
    pub verdict: BarVerdict,
}

impl BarScan {
    pub fn contrast(&self) -> f64 {
        self.peak - self.avg_nearby
    }
}

/// Whether the frame shows a filled loading bar in its bottom quarter.
pub fn has_filled_progress_bar(frame: &RgbaFrame) -> bool {
    scan_progress_bar(frame).is_some_and(|s| s.verdict == BarVerdict::Bar)
}

/// Scans the bottom-quarter band; `None` when the band is empty (tiny frames).
pub fn scan_progress_bar(frame: &RgbaFrame) -> Option<BarScan> {
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    let (w, h) = (width as f64, height as f64);
    let y_start = (h * BAR_SCAN_Y_START_FRAC).floor() as usize;
    let x_start = (w * BAR_SCAN_X_START_FRAC).floor() as usize;
    let x_end = (w * BAR_SCAN_X_END_FRAC).floor() as usize;
    let row_width = x_end.checked_sub(x_start).filter(|&n| n > 0)?;
    if height <= y_start {
        return None;
    }

    let data = frame.data();
    let fracs: Vec<f64> = (y_start..height)
        .map(|y| {
            let row = (y * width + x_start) * 4;
            let bright = data[row..row + row_width * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| srgb_grey(px[0], px[1], px[2]) > BAR_BRIGHT_PIXEL_THRESHOLD)
                .count();
            bright as f64 / row_width as f64
        })
        .collect();
    let rows = fracs.len();

    let peak_row = (1..rows).fold(0, |best, i| if fracs[i] > fracs[best] { i } else { best });
    let peak = fracs[peak_row];

    // Offsets scale with the whole frame height, not the band.
    let offset = (js_round(h * ISOLATION_OFFSET_FRAC) as usize).max(3);
    let band = (js_round(h * ISOLATION_BAND_FRAC) as usize).max(2);
    let above = &fracs[peak_row.saturating_sub(offset + band)..peak_row.saturating_sub(offset)];
    let below = &fracs[(peak_row + offset).min(rows)..(peak_row + offset + band).min(rows)];
    let nearby_len = above.len() + below.len();
    let avg_nearby = if nearby_len == 0 {
        0.0
    } else {
        above.iter().chain(below).sum::<f64>() / nearby_len as f64
    };

    let plateau_threshold = peak * PLATEAU_STABILITY_RATIO;
    let (mut lo, mut hi) = (peak_row, peak_row);
    while lo > 0 && fracs[lo - 1] >= plateau_threshold {
        lo -= 1;
    }
    while hi < rows - 1 && fracs[hi + 1] >= plateau_threshold {
        hi += 1;
    }
    let plateau_rows = hi - lo + 1;
    let min_plateau_rows = (js_round(h * PLATEAU_MIN_HEIGHT_FRAC) as usize).max(2);

    let verdict = if !(BAR_MIN_FILL_FRAC..=BAR_MAX_FILL_FRAC).contains(&peak) {
        BarVerdict::FillOutOfRange
    } else if peak - avg_nearby < BAR_MIN_ISOLATION_CONTRAST {
        BarVerdict::NotIsolated
    } else if plateau_rows < min_plateau_rows {
        BarVerdict::NoPlateau
    } else {
        BarVerdict::Bar
    };
    Some(BarScan {
        peak_row,
        peak,
        avg_nearby,
        plateau_rows,
        min_plateau_rows,
        verdict,
    })
}

/// Grey level of an sRGB pixel as sharp/libvips `greyscale()` computes it:
/// Rec. 709 luminance in linear light, re-encoded with the sRGB curve. Not a
/// luma on the gamma-encoded bytes, which reads darker on saturated colours
/// (dark red `65,18,12` is 34 here).
///
/// Mirrors libvips 8.18 step by step (`vips_col_sRGB2scRGB_8`, then
/// `vips_col_scRGB2BW_8`): `f32` arithmetic, a 256-entry decoding table, and
/// an *integer* 257-entry encoding table read with linear interpolation, which
/// is why it differs by ±1 from the exact curve on about 17 % of colours.
/// Checked against sharp 0.35.6 on all 2^24 colours: 38 differ (by 1, on
/// interpolation ties), none across [`BAR_BRIGHT_PIXEL_THRESHOLD`].
#[expect(clippy::many_single_char_names, reason = "colour channels")]
pub fn srgb_grey(r: u8, g: u8, b: u8) -> u8 {
    let tables = &*TABLES;
    let y = 0.2126_f32 * tables.to_linear[usize::from(r)]
        + 0.7152_f32 * tables.to_linear[usize::from(g)]
        + 0.0722_f32 * tables.to_linear[usize::from(b)];
    let yf = (y * 255.0).clamp(0.0, 255.0);
    let i = yf as usize;
    let (lo, hi) = (tables.to_srgb[i] as f32, tables.to_srgb[i + 1] as f32);
    (lo + (hi - lo) * (yf - i as f32)).round_ties_even() as u8
}

struct Tables {
    /// libvips `vips_v2Y_8`.
    to_linear: [f32; 256],
    /// libvips `vips_Y2v_8`, with the extra interpolation element.
    to_srgb: [i32; 257],
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let unit = |i: usize| (i as f64 / 255.0) as f32;
    let to_linear = std::array::from_fn(|i| {
        let f = unit(i);
        if f64::from(f) <= 0.040_45 {
            (f64::from(f) / 12.92) as f32
        } else {
            let shifted = (f64::from(f) + 0.055) as f32;
            let scaled = (f64::from(shifted) / f64::from(1.055_f32)) as f32;
            f64::from(scaled).powf(2.4) as f32
        }
    });
    let mut to_srgb = [0_i32; 257];
    for (i, v) in to_srgb.iter_mut().take(256).enumerate() {
        let y = unit(i);
        let encoded = if f64::from(y) <= 0.003_130_8 {
            (12.92 * f64::from(y)) as f32
        } else {
            let p = f64::from(y).powf(f64::from((1.0_f64 / 2.4) as f32)) as f32;
            let m = (1.055 * f64::from(p)) as f32;
            (f64::from(m) - 0.055) as f32
        };
        *v = ((255.0 * f64::from(encoded)) as f32).round_ties_even() as i32;
    }
    to_srgb[256] = to_srgb[255];
    Tables { to_linear, to_srgb }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_matches_sharp_reference_values() {
        let cases = [
            ((10, 10, 10), 10),
            ((65, 18, 12), 34),
            ((10, 35, 14), 30),
            ((44, 34, 8), 35),
            ((255, 0, 0), 127),
            ((0, 255, 0), 220),
            ((0, 0, 255), 76),
            ((255, 255, 255), 255),
            ((128, 128, 128), 128),
            ((40, 40, 40), 40),
            ((41, 41, 41), 41),
        ];
        for ((r, g, b), grey) in cases {
            assert_eq!(srgb_grey(r, g, b), grey, "rgb({r},{g},{b})");
        }
    }

    /// Colours where libvips' interpolated encoding table departs from the
    /// exact sRGB curve (sharp 0.35.6 output), including threshold crossings.
    #[test]
    fn grey_follows_libvips_where_it_departs_from_the_exact_curve() {
        let cases = [
            ((1, 211, 124), 185),
            ((3, 50, 25), 42),
            ((3, 128, 3), 109),
            ((4, 105, 193), 105),
            ((4, 222, 160), 196),
            ((5, 200, 94), 173),
            ((6, 178, 28), 154),
            ((8, 55, 174), 69),
            ((1, 26, 124), 40),
            ((3, 15, 138), 40),
            ((4, 21, 130), 40),
            ((4, 47, 39), 40),
        ];
        for ((r, g, b), grey) in cases {
            assert_eq!(srgb_grey(r, g, b), grey, "rgb({r},{g},{b})");
        }
    }

    /// sharp 0.35.6 rates 16 435 369 of the 2^24 colours brighter than 40; the
    /// emulation must agree on every one of them, not just on samples.
    #[test]
    fn bright_pixel_classification_matches_sharp_on_every_colour() {
        let bright = (0..1_u32 << 24)
            .filter(|&c| srgb_grey((c >> 16) as u8, (c >> 8) as u8, c as u8) > BAR_BRIGHT_PIXEL_THRESHOLD)
            .count();
        assert_eq!(bright, 16_435_369);
    }

    #[test]
    fn tiny_frames_have_no_band() {
        let frame = RgbaFrame::new(1, 1, vec![255; 4]).unwrap();
        assert_eq!(scan_progress_bar(&frame), None);
        assert!(!has_filled_progress_bar(&frame));
    }
}
