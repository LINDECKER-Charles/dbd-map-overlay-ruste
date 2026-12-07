//! Recognition results and their grouping into lines (`processRecognition`).

use crate::geometry::Point;

/// Items under this confidence are dropped (inclusive bound).
const RECOGNITION_SCORE_THRESHOLD: f64 = 0.5;
/// Two consecutive items are on the same line when their tops are at most this
/// fraction of the line's average height apart.
const LINE_MERGE_THRESHOLD_RATIO: f64 = 0.5;

/// A detected text box, in pixels of the recognised image (the ROI crop).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Integer corners `[top-left, top-right, bottom-right, bottom-left]`.
    pub points: [Point; 4],
}

/// One recognised text box.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrItem {
    /// Concatenated CTC classes, never trimmed.
    pub text: String,
    /// Mean of the emitted steps' probabilities, `0.0..=1.0`.
    pub confidence: f64,
    pub bounds: TextBox,
}

/// Everything read in one image: items in reading order (lines flattened) and
/// the text joined with `' '` inside a line and `'\n'` between lines.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OcrOutput {
    pub items: Vec<OcrItem>,
    pub text: String,
}

/// Drops low-confidence items and joins the rest line by line. The gap is
/// measured against the previous item, not the start of the line.
pub(crate) fn group_lines(results: Vec<OcrItem>) -> OcrOutput {
    let items: Vec<OcrItem> = results
        .into_iter()
        .filter(|item| item.confidence >= RECOGNITION_SCORE_THRESHOLD)
        .collect();
    let Some(first) = items.first() else {
        return OcrOutput::default();
    };
    let mut text = first.text.clone();
    let mut line_heights = vec![f64::from(first.bounds.height)];
    for pair in items.windows(2) {
        let (previous, current) = (&pair[0], &pair[1]);
        let gap = (f64::from(current.bounds.y) - f64::from(previous.bounds.y)).abs();
        let average_height = line_heights.iter().sum::<f64>() / line_heights.len() as f64;
        if gap <= average_height * LINE_MERGE_THRESHOLD_RATIO {
            text.push(' ');
            line_heights.push(f64::from(current.bounds.height));
        } else {
            text.push('\n');
            line_heights.clear();
            line_heights.push(f64::from(current.bounds.height));
        }
        text.push_str(&current.text);
    }
    OcrOutput { items, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, confidence: f64, y: u32, height: u32) -> OcrItem {
        OcrItem {
            text: text.to_owned(),
            confidence,
            bounds: TextBox {
                x: 0,
                y,
                width: 10,
                height,
                points: [Point::default(); 4],
            },
        }
    }

    #[test]
    fn confidence_threshold_is_inclusive() {
        let out = group_lines(vec![item("low", 0.49, 0, 10), item("kept", 0.5, 0, 10)]);
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.text, "kept");
    }

    #[test]
    fn close_tops_share_a_line() {
        let out = group_lines(vec![item("a", 0.9, 10, 20), item("b", 0.9, 19, 20)]);
        assert_eq!(out.text, "a b");
    }

    #[test]
    fn distant_tops_start_a_new_line() {
        let out = group_lines(vec![item("a", 0.9, 10, 20), item("b", 0.9, 25, 20)]);
        assert_eq!(out.text, "a\nb");
    }

    #[test]
    fn the_gap_is_measured_against_the_previous_item() {
        let out = group_lines(vec![
            item("a", 0.9, 10, 20),
            item("b", 0.9, 19, 20),
            item("c", 0.9, 28, 20),
        ]);
        assert_eq!(out.text, "a b c");
    }

    #[test]
    fn nothing_confident_reads_as_empty() {
        assert_eq!(group_lines(vec![item("x", 0.1, 0, 10)]), OcrOutput::default());
        assert_eq!(group_lines(Vec::new()), OcrOutput::default());
    }
}
