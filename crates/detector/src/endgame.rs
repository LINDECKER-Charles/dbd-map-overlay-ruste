//! End-of-match screen: the "CONTINUE" button (upstream `endgame-detector.js`).

use std::collections::HashSet;

use crate::frame::RgbaFrame;
use crate::ports::{OcrError, OcrLine, TextRecognizer};
use crate::rois::ENDGAME_ROI;
use crate::text::{js_to_fixed_2, js_trim, letters_lowercase};

/// PaddleOCR reads the real button at 0.97-1.00 on every endgame capture;
/// gameplay pixels spelling stray words score far lower.
pub const CONFIDENT_MIN: f32 = 0.85;

/// Used when no localised label is supplied.
const DEFAULT_KEYWORD: &str = "continue";

/// Outcome of one read of the button corner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EndgameReading {
    pub seen: bool,
    /// At least one match read at [`CONFIDENT_MIN`] or above: one read suffices.
    pub confident: bool,
    /// What matched, with confidences (`"CONTINUE" (0.99)`), for diagnostics.
    pub text: String,
}

/// Recognises the `CONTINUE` button in any of the game languages.
#[derive(Debug, Clone)]
pub struct EndgameDetector {
    targets: HashSet<String>,
}

impl EndgameDetector {
    /// `keywords`: the localised button labels; empty means English only.
    pub fn new<I, S>(keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut keywords: Vec<String> = keywords.into_iter().map(|k| k.as_ref().to_owned()).collect();
        if keywords.is_empty() {
            keywords.push(DEFAULT_KEYWORD.to_owned());
        }
        let targets = keywords
            .iter()
            .map(|k| letters_lowercase(js_trim(&k.to_lowercase())))
            .filter(|k| !k.is_empty())
            .collect();
        Self { targets }
    }

    /// OCRs the bottom-right corner of `frame`.
    pub fn detect(&self, ocr: &dyn TextRecognizer, frame: &RgbaFrame) -> Result<EndgameReading, OcrError> {
        Ok(self.evaluate(&ocr.recognize(frame, ENDGAME_ROI)?))
    }

    /// Whole-token comparison on letters only: `CONTINUE|` (button glyph fused
    /// to the word) matches, `CONTINUED` does not.
    pub fn evaluate(&self, lines: &[OcrLine]) -> EndgameReading {
        let matches: Vec<&OcrLine> = lines
            .iter()
            .filter(|l| self.targets.contains(&letters_lowercase(&l.text)))
            .collect();
        EndgameReading {
            seen: !matches.is_empty(),
            confident: matches.iter().any(|l| l.confidence >= CONFIDENT_MIN),
            text: matches
                .iter()
                .map(|l| format!("\"{}\" ({})", l.text, js_to_fixed_2(f64::from(l.confidence))))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

#[cfg(test)]
mod tests {
    use dbd_core::game_names::GameNames;

    use super::*;
    use crate::name_index::NameIndex;

    fn line(text: &str, confidence: f32) -> OcrLine {
        OcrLine {
            text: text.to_owned(),
            confidence,
        }
    }

    /// Stands in for the OCR of one capture: returns `lines` for the endgame ROI.
    struct Scripted(Vec<OcrLine>);

    impl TextRecognizer for Scripted {
        fn recognize(&self, _: &RgbaFrame, roi: crate::frame::Roi) -> Result<Vec<OcrLine>, OcrError> {
            assert_eq!(roi, ENDGAME_ROI, "the detector must read only the button corner");
            Ok(self.0.clone())
        }
    }

    fn english() -> EndgameDetector {
        EndgameDetector::new(Vec::<String>::new())
    }

    fn frame() -> RgbaFrame {
        RgbaFrame::new(4, 4, vec![0; 64]).unwrap()
    }

    #[test]
    fn endgame_screens_are_seen_and_read_confidently() {
        // What PaddleOCR reads in the corner of the five endgame fixtures.
        for lines in [
            vec![line("CONTINUE", 0.99)],
            vec![line("BACK", 0.98), line("CONTINUE", 0.97)],
            vec![line("CONTINUE", 1.0)],
        ] {
            let r = english().detect(&Scripted(lines), &frame()).unwrap();
            assert!(r.seen && r.confident, "{r:?}");
        }
    }

    #[test]
    fn non_endgame_screens_are_not_seen() {
        for lines in [
            vec![],
            vec![line("READY", 0.99), line("165 454", 0.95)],
            vec![line("CONTINUED", 0.99)],
        ] {
            assert!(!english().detect(&Scripted(lines), &frame()).unwrap().seen);
        }
    }

    #[test]
    fn keyword_matches_as_a_whole_word_only() {
        let d = english();
        assert!(d.evaluate(&[line("CONTINUE", 0.99)]).seen);
        assert!(!d.evaluate(&[line("CONTINUED", 0.99)]).seen);
        assert!(
            d.evaluate(&[line("CONTINUE|", 0.99)]).seen,
            "a fused button glyph is not a letter"
        );
        assert!(d.evaluate(&[line(" Continue ", 0.99)]).seen);
        assert!(!d.evaluate(&[line("PRESS CONTINUE NOW", 0.99)]).seen);
    }

    #[test]
    fn confidence_threshold_and_diagnostic_text() {
        let d = english();
        let low = d.evaluate(&[line("CONTINUE", 0.84)]);
        assert!(low.seen && !low.confident);
        assert!(d.evaluate(&[line("CONTINUE", 0.85)]).confident);
        let r = d.evaluate(&[line("CONTINUE", 0.6), line("noise", 0.9), line("continue|", 0.99)]);
        assert!(r.confident);
        assert_eq!(r.text, "\"CONTINUE\" (0.60), \"continue|\" (0.99)");
    }

    #[test]
    fn every_bundled_language_label_is_recognised() {
        let index = NameIndex::build(&GameNames::bundled());
        let d = EndgameDetector::new(&index.continue_keywords);
        for label in [
            "FORTFAHREN",
            "CONTINUAR",
            "CONTINUER",
            "CONTINUA",
            "続ける",
            "계속",
            "KONTYNUUJ",
            "ПРОДОЛЖИТЬ",
            "ดำเนินการต่อ",
            "DEVAM ET",
            "继续",
            "繼續",
        ] {
            assert!(d.evaluate(&[line(label, 0.99)]).confident, "{label}");
        }
        assert!(!d.evaluate(&[line("CONTINUED", 0.99)]).seen);
    }
}
