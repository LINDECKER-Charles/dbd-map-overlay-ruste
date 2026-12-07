//! Custom versus public lobby, from the name roster (upstream `lobby-classifier.js`).
//!
//! A custom cannot start without a killer and one survivor, so its roster
//! always shows 2+ name rows; public screens show 0-1. PaddleOCR also reads
//! HUD labels, perks, currency and replay toasts in that corner, hence the
//! shape rules on each line.

use crate::frame::RgbaFrame;
use crate::ports::{OcrError, OcrLine, TextRecognizer};
use crate::rois::LOBBY_ROI;
use crate::text::{is_js_whitespace, is_letter, js_trim};

/// Rejects "You" and the currency row ("165 454").
pub const MIN_LINE_LETTERS: usize = 6;
/// Rejects replay toasts ("Started recording in the replay session").
pub const MAX_LINE_WORDS: usize = 4;
pub const MIN_CONFIDENCE: f32 = 0.9;
/// Host + one bot, the smallest startable custom, reads exactly two rows.
pub const CUSTOM_LOBBY_MIN_LINES: usize = 2;

/// Whether a recognised line looks like a player or bot name: letter-rich,
/// short, confident and not all caps (HUD labels are; names show as typed).
/// Text without case (CJK, Thai) never qualifies, as upstream.
pub fn looks_like_player_name(line: &OcrLine) -> bool {
    let text = js_trim(&line.text);
    if text.chars().filter(|&c| is_letter(c)).count() < MIN_LINE_LETTERS {
        return false;
    }
    if line.confidence < MIN_CONFIDENCE {
        return false;
    }
    if text.split(is_js_whitespace).filter(|w| !w.is_empty()).count() > MAX_LINE_WORDS {
        return false;
    }
    text != text.to_uppercase()
}

/// Whether the roster lines read in [`LOBBY_ROI`] are those of a custom lobby.
pub fn is_custom_roster(lines: &[OcrLine]) -> bool {
    lines.iter().filter(|l| looks_like_player_name(l)).count() >= CUSTOM_LOBBY_MIN_LINES
}

/// OCRs the roster corner of a lobby capture.
pub fn is_custom_lobby(ocr: &dyn TextRecognizer, frame: &RgbaFrame) -> Result<bool, OcrError> {
    Ok(is_custom_roster(&ocr.recognize(frame, LOBBY_ROI)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Roi;

    fn lines(items: &[(&str, f32)]) -> Vec<OcrLine> {
        items
            .iter()
            .map(|(t, c)| OcrLine {
                text: (*t).to_owned(),
                confidence: *c,
            })
            .collect()
    }

    /// Stands in for the OCR of one capture: returns its roster-corner lines.
    struct Scripted(Vec<OcrLine>);

    impl TextRecognizer for Scripted {
        fn recognize(&self, _: &RgbaFrame, roi: Roi) -> Result<Vec<OcrLine>, OcrError> {
            assert_eq!(roi, LOBBY_ROI, "the classifier must read only the roster corner");
            Ok(self.0.clone())
        }
    }

    fn classify(items: &[(&str, f32)]) -> bool {
        let frame = RgbaFrame::new(4, 4, vec![0; 64]).unwrap();
        is_custom_lobby(&Scripted(lines(items)), &frame).unwrap()
    }

    #[test]
    fn custom_lobbies_with_a_visible_roster_are_custom() {
        // lobby-custom / -killer-2 / -survivor: several name rows.
        assert!(classify(&[
            ("Anonymous", 0.98),
            ("Dwight Fairfield_01", 0.97),
            ("Meg Thomas_02", 0.96),
            ("165 454", 0.99),
        ]));
        // lobby-custom-one-player: host + one bot, exactly two rows.
        assert!(classify(&[("HostPlayer", 0.97), ("Dwight Fairfield_01", 0.95)]));
    }

    #[test]
    fn public_lobby_without_roster_is_not_custom() {
        assert!(!classify(&[("READY", 0.99), ("165 454", 0.98)]));
        assert!(!classify(&[]));
    }

    #[test]
    fn gameplay_hud_labels_and_replay_toast_are_not_roster_rows() {
        assert!(!classify(&[
            ("DISTRACTION", 0.99),
            ("ASSIST", 0.99),
            ("BOLD", 0.98),
            ("Started recording in the replay session", 0.97),
        ]));
    }

    #[test]
    fn endgame_scoreboard_with_you_and_currency_is_not_custom() {
        assert!(!classify(&[("You", 0.99), ("165 454", 0.99), ("Anonymous", 0.98)]));
    }

    #[test]
    fn in_match_menu_is_not_custom() {
        assert!(!classify(&[("TAB", 0.99), ("MATCH DETAILS", 0.99)]));
    }

    #[test]
    fn name_shape_rules() {
        let name = |t: &str, c: f32| looks_like_player_name(&lines(&[(t, c)])[0]);
        assert!(name("Anonymous", 0.9));
        assert!(!name("Anonymous", 0.89), "low confidence");
        assert!(!name("Ab1 C", 0.99), "fewer than 6 letters");
        assert!(name("  Ab Cd Ef  ", 0.99));
        assert!(!name("One two three four five", 0.99), "more than 4 words");
        assert!(name("One two three four", 0.99));
        assert!(!name("DISTRACTION", 0.99), "all caps");
        assert!(!name("プレイヤー名前", 0.99), "uncased scripts never count");
        assert!(name("straße", 0.99), "full Unicode uppercasing (ß → SS)");
    }
}
