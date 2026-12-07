//! CTC text-line recognition: reading order, per-box input preparation and
//! greedy CTC decoding (`text-recognition/service.ts`).

use std::cmp::Ordering;

use crate::raster::{Normalization, RgbImage};
use crate::result::TextBox;

pub(crate) const INPUT_HEIGHT: usize = 48;
/// Minimum input width; with the height it seeds the frame's widest ratio.
const MIN_INPUT_WIDTH: usize = 320;
/// Boxes whose tops are closer than this are on the same line for ordering.
const SAME_LINE_PIXEL_THRESHOLD: f64 = 10.0;

/// Maps `[0, 255]` to `[-1, 1]`.
const NORMALIZATION: Normalization = Normalization {
    mean: [127.5; 3],
    norm: [1.0 / 127.5; 3],
};

/// Sorts boxes top-to-bottom then left-to-right on their top-left corner, then
/// lets a box bubble left past neighbours whose tops are within 10 px.
pub(crate) fn sort_reading_order(boxes: &mut [TextBox]) {
    let cmp = |a: f64, b: f64| a.partial_cmp(&b).unwrap_or(Ordering::Equal);
    boxes.sort_by(|a, b| cmp(a.points[0].y, b.points[0].y).then_with(|| cmp(a.points[0].x, b.points[0].x)));
    for i in 0..boxes.len().saturating_sub(1) {
        for j in (0..=i).rev() {
            let (current, next) = (boxes[j].points[0], boxes[j + 1].points[0]);
            if (next.y - current.y).abs() < SAME_LINE_PIXEL_THRESHOLD && next.x < current.x {
                boxes.swap(j, j + 1);
            } else {
                break;
            }
        }
    }
}

/// The widest width/height ratio of the frame, which fixes a common padded
/// input width for all its boxes.
pub(crate) fn max_wh_ratio(boxes: &[TextBox]) -> f64 {
    let base = MIN_INPUT_WIDTH as f64 / INPUT_HEIGHT as f64;
    boxes.iter().map(box_wh_ratio).fold(base, f64::max)
}

fn box_wh_ratio(text_box: &TextBox) -> f64 {
    let p = &text_box.points;
    let width = p[0].distance(p[1]).max(p[2].distance(p[3])).max(1.0);
    let height = p[0].distance(p[3]).max(p[1].distance(p[2])).max(1.0);
    if height / width >= 1.5 {
        height / width
    } else {
        width / height
    }
}

/// A prepared recognition input: `[1, 3, 48, width]` tensor data.
#[derive(Debug)]
pub(crate) struct RecognitionInput {
    pub data: Vec<f32>,
    pub width: usize,
}

/// Resizes the crop to height 48 keeping its aspect ratio and right-pads it
/// with zeros (in normalised space) to the frame's common width, or to the
/// model's static width when it has one.
pub(crate) fn prepare_input(crop: &RgbImage, max_wh_ratio: f64, fixed_width: Option<usize>) -> RecognitionInput {
    let height = INPUT_HEIGHT as f64;
    let proportional = (height * (crop.width as f64 / crop.height as f64)).ceil() as usize;
    let target = fixed_width.unwrap_or_else(|| {
        MIN_INPUT_WIDTH
            .max(proportional)
            .max((height * max_wh_ratio).ceil() as usize)
    });
    let resized_width = proportional.min(target).max(1);
    let resized = crop.resize_bilinear(resized_width, INPUT_HEIGHT);
    RecognitionInput {
        data: resized.to_bgr_tensor(NORMALIZATION, target),
        width: target,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Decoded {
    pub text: String,
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "recognition dictionary length {dictionary} is too small for model output classes {classes}; expected at least {}",
    classes - 1
)]
pub(crate) struct DictionaryTooSmall {
    pub dictionary: usize,
    pub classes: usize,
}

/// Greedy CTC decoding of `[steps, classes]` probabilities: per-step argmax
/// (first maximum wins), repeats collapsed, class 0 is the blank and class
/// `i >= 1` is `dictionary[i - 1]`. Confidence is the mean probability of the
/// emitted steps, `0.0` when nothing is emitted.
pub(crate) fn ctc_decode(
    probabilities: &[f32],
    steps: usize,
    classes: usize,
    dictionary: &[String],
) -> Result<Decoded, DictionaryTooSmall> {
    if dictionary.len() + 1 < classes {
        return Err(DictionaryTooSmall {
            dictionary: dictionary.len(),
            classes,
        });
    }
    let mut text = String::new();
    let mut sum = 0.0f64;
    let mut emitted = 0usize;
    let mut last = None;
    for row in probabilities.chunks_exact(classes).take(steps) {
        let (index, score) =
            row.iter().enumerate().fold(
                (0, f32::NEG_INFINITY),
                |best, (i, &v)| {
                    if v > best.1 { (i, v) } else { best }
                },
            );
        if last == Some(index) {
            continue;
        }
        last = Some(index);
        if index == 0 {
            continue;
        }
        text.push_str(&dictionary[index - 1]);
        sum += f64::from(score);
        emitted += 1;
    }
    let confidence = if emitted > 0 { sum / emitted as f64 } else { 0.0 };
    Ok(Decoded { text, confidence })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;

    fn quad_box(x: f64, y: f64, w: f64, h: f64) -> TextBox {
        TextBox {
            x: x as u32,
            y: y as u32,
            width: w as u32,
            height: h as u32,
            points: [
                Point::new(x, y),
                Point::new(x + w, y),
                Point::new(x + w, y + h),
                Point::new(x, y + h),
            ],
        }
    }

    fn dict(chars: &str) -> Vec<String> {
        chars.chars().map(String::from).collect()
    }

    /// One-hot rows for `classes` classes, with probability 0.9 on the chosen class.
    fn one_hot(sequence: &[usize], classes: usize) -> Vec<f32> {
        sequence
            .iter()
            .flat_map(|&c| (0..classes).map(move |i| if i == c { 0.9 } else { 0.1 / (classes - 1) as f32 }))
            .collect()
    }

    #[test]
    fn ctc_collapses_repeats_and_skips_blanks() {
        // Classes: blank, a, b, ' '.
        let d = vec!["a".to_owned(), "b".to_owned(), " ".to_owned()];
        let probs = one_hot(&[0, 1, 1, 0, 1, 2], 4);
        let decoded = ctc_decode(&probs, 6, 4, &d).unwrap();
        assert_eq!(decoded.text, "aab");
        assert!((decoded.confidence - f64::from(0.9f32)).abs() < 1e-12);
    }

    #[test]
    fn ctc_keeps_the_trailing_space_class() {
        let d = vec!["a".to_owned(), " ".to_owned()];
        let decoded = ctc_decode(&one_hot(&[1, 2, 1], 3), 3, 3, &d).unwrap();
        assert_eq!(decoded.text, "a a");
    }

    #[test]
    fn ctc_with_nothing_emitted_has_zero_confidence() {
        let decoded = ctc_decode(&one_hot(&[0, 0, 0], 3), 3, 3, &dict("ab")).unwrap();
        assert_eq!(
            decoded,
            Decoded {
                text: String::new(),
                confidence: 0.0
            }
        );
    }

    #[test]
    fn ctc_rejects_a_dictionary_without_the_space_class() {
        // C classes need C-1 entries: blank is implicit, the space class is the last.
        let err = ctc_decode(&one_hot(&[1], 4), 1, 4, &dict("ab")).unwrap_err();
        assert_eq!(
            err,
            DictionaryTooSmall {
                dictionary: 2,
                classes: 4
            }
        );
    }

    #[test]
    fn ctc_ties_go_to_the_first_class() {
        let probs = vec![0.4f32, 0.4, 0.2];
        assert_eq!(ctc_decode(&probs, 1, 3, &dict("ab")).unwrap().text, "");
    }

    #[test]
    fn reading_order_is_rows_then_columns_with_a_same_line_tolerance() {
        let mut boxes = vec![
            quad_box(200.0, 52.0, 50.0, 20.0),
            quad_box(10.0, 100.0, 50.0, 20.0),
            quad_box(20.0, 45.0, 50.0, 20.0),
        ];
        sort_reading_order(&mut boxes);
        let order: Vec<u32> = boxes.iter().map(|b| b.x).collect();
        assert_eq!(order, vec![20, 200, 10]);
        // Within 10 px a box further left moves before an earlier, higher one.
        let mut boxes = vec![quad_box(200.0, 40.0, 50.0, 20.0), quad_box(20.0, 49.0, 50.0, 20.0)];
        sort_reading_order(&mut boxes);
        assert_eq!(boxes.iter().map(|b| b.x).collect::<Vec<_>>(), vec![20, 200]);
    }

    #[test]
    fn the_widest_box_sets_the_common_ratio() {
        assert!((max_wh_ratio(&[]) - 320.0 / 48.0).abs() < 1e-12);
        let boxes = [quad_box(0.0, 0.0, 100.0, 10.0), quad_box(0.0, 0.0, 20.0, 10.0)];
        assert!((max_wh_ratio(&boxes) - 10.0).abs() < 1e-12);
        // Tall boxes count by height / width.
        assert!((max_wh_ratio(&[quad_box(0.0, 0.0, 10.0, 120.0)]) - 12.0).abs() < 1e-12);
    }

    #[test]
    fn inputs_are_height_48_and_padded_to_the_common_width() {
        let crop = RgbImage::new(100, 20, vec![255; 100 * 20 * 3]);
        let input = prepare_input(&crop, 10.0, None);
        assert_eq!(input.width, 480);
        assert_eq!(input.data.len(), 3 * 48 * 480);
        // ceil(48 * 100 / 20) = 240 resized columns of white (1.0), then zeros.
        assert!((input.data[239] - 1.0).abs() < 1e-6);
        assert!(input.data[240].abs() < f32::EPSILON);
        let narrow = prepare_input(&RgbImage::new(10, 20, vec![0; 10 * 20 * 3]), 1.0, None);
        assert_eq!(narrow.width, 320);
        assert_eq!(prepare_input(&crop, 10.0, Some(200)).width, 200);
    }
}
