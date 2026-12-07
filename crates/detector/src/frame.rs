//! Captured frames and regions of interest, shared by capture, OCR and detection.

use std::sync::Arc;

/// A captured frame, tightly packed RGBA8 rows (`width * height * 4` bytes).
///
/// The buffer is reference-counted so a frame can be handed to the OCR worker
/// and the pixel heuristics without copying.
#[derive(Clone)]
pub struct RgbaFrame {
    width: u32,
    height: u32,
    data: Arc<[u8]>,
}

impl RgbaFrame {
    /// Wraps an RGBA8 buffer. Returns `None` when the buffer length does not
    /// match the dimensions or a dimension is zero.
    pub fn new(width: u32, height: u32, data: impl Into<Arc<[u8]>>) -> Option<Self> {
        let data = data.into();
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        (width > 0 && height > 0 && data.len() == expected).then_some(Self { width, height, data })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw RGBA8 bytes, row-major.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// RGBA value of the pixel at `(x, y)`. Panics when out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }

    /// Copies the pixels inside `rect` into a packed RGB8 buffer (alpha dropped),
    /// the input layout expected by the OCR engine.
    pub fn crop_rgb(&self, rect: PixelRect) -> Vec<u8> {
        let mut out = Vec::with_capacity(rect.width as usize * rect.height as usize * 3);
        let stride = self.width as usize * 4;
        for y in rect.top..rect.top + rect.height {
            let row = y as usize * stride;
            let start = row + rect.left as usize * 4;
            let end = start + rect.width as usize * 4;
            for px in self.data[start..end].as_chunks::<4>().0 {
                out.extend_from_slice(&px[..3]);
            }
        }
        out
    }
}

impl std::fmt::Debug for RgbaFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RgbaFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// A region of interest in fractions of the frame (`0.0..=1.0`).
///
/// `width`/`height` of `None` mean "up to the right/bottom edge".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roi {
    pub x: f64,
    pub y: f64,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

impl Roi {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width: Some(width),
            height: Some(height),
        }
    }

    /// The whole frame.
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: None,
        height: None,
    };
}

/// A region of interest resolved to pixels, always inside the frame and at least 1×1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// Resolves a fractional ROI against a `frame_width × frame_height` frame.
///
/// The origin is floored and the size is clamped to what remains of the frame:
/// rounding both overflowed by one pixel on 1366-pixel-wide frames upstream,
/// which made every crop fail and stalled the end-of-match detector.
pub fn crop_rect(frame_width: u32, frame_height: u32, roi: Roi) -> PixelRect {
    let clamp01 = |v: f64| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let (w, h) = (f64::from(frame_width), f64::from(frame_height));
    let x = clamp01(roi.x);
    let y = clamp01(roi.y);
    let bw = roi.width.unwrap_or(1.0 - x);
    let bh = roi.height.unwrap_or(1.0 - y);
    let left = ((w * x).floor() as u32).min(frame_width.saturating_sub(1));
    let top = ((h * y).floor() as u32).min(frame_height.saturating_sub(1));
    let width = (js_round(w * bw) as u32).min(frame_width - left).max(1);
    let height = (js_round(h * bh) as u32).min(frame_height - top).max(1);
    PixelRect {
        left,
        top,
        width,
        height,
    }
}

/// `Math.round`: halves round towards positive infinity.
pub(crate) fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP_NAME: Roi = Roi::new(0.0, 0.65, 0.85, 0.30);
    const ENDGAME: Roi = Roi::new(0.75, 0.90, 1.0 - 0.75, 1.0 - 0.90);
    const LOBBY: Roi = Roi::new(0.85, 0.0, 1.0 - 0.85, 0.45);

    fn rect(l: u32, t: u32, w: u32, h: u32) -> PixelRect {
        PixelRect {
            left: l,
            top: t,
            width: w,
            height: h,
        }
    }

    #[test]
    fn rois_resolve_like_upstream_on_common_resolutions() {
        let cases = [
            (
                (1920, 1080),
                rect(0, 702, 1632, 324),
                rect(1440, 972, 480, 108),
                rect(1632, 0, 288, 486),
            ),
            (
                (2560, 1440),
                rect(0, 936, 2176, 432),
                rect(1920, 1296, 640, 144),
                rect(2176, 0, 384, 648),
            ),
            (
                (3840, 2160),
                rect(0, 1404, 3264, 648),
                rect(2880, 1944, 960, 216),
                rect(3264, 0, 576, 972),
            ),
            (
                (1366, 768),
                rect(0, 499, 1161, 230),
                rect(1024, 691, 342, 77),
                rect(1161, 0, 205, 346),
            ),
            (
                (7680, 4320),
                rect(0, 2808, 6528, 1296),
                rect(5760, 3888, 1920, 432),
                rect(6528, 0, 1152, 1944),
            ),
        ];
        for ((w, h), map, end, lobby) in cases {
            assert_eq!(crop_rect(w, h, MAP_NAME), map, "map name {w}x{h}");
            assert_eq!(crop_rect(w, h, ENDGAME), end, "endgame {w}x{h}");
            assert_eq!(crop_rect(w, h, LOBBY), lobby, "lobby {w}x{h}");
        }
    }

    #[test]
    fn crop_never_leaves_the_frame() {
        let r = crop_rect(10, 10, Roi::new(1.5, -1.0, 2.0, 2.0));
        assert_eq!(r, rect(9, 0, 1, 10));
        assert_eq!(crop_rect(10, 10, Roi::FULL), rect(0, 0, 10, 10));
    }

    #[test]
    fn frame_rejects_mismatched_buffers() {
        assert!(RgbaFrame::new(2, 2, vec![0u8; 16]).is_some());
        assert!(RgbaFrame::new(2, 2, vec![0u8; 15]).is_none());
        assert!(RgbaFrame::new(0, 2, Vec::<u8>::new()).is_none());
    }

    #[test]
    fn crop_rgb_drops_alpha() {
        let data: Vec<u8> = (0..16).collect();
        let f = RgbaFrame::new(2, 2, data).unwrap();
        assert_eq!(f.crop_rgb(rect(1, 1, 1, 1)), vec![12, 13, 14]);
    }
}
