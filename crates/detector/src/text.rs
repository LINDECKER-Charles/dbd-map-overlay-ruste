//! JavaScript string semantics the upstream thresholds were tuned against.

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

/// JavaScript `\s` / `String.prototype.trim` whitespace (`WhiteSpace` + `LineTerminator`).
/// Differs from [`char::is_whitespace`]: includes U+FEFF, excludes U+0085.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// `/\p{L}/u`: general category Letter (not [`char::is_alphabetic`], which also
/// accepts combining marks such as Thai vowels).
pub(crate) fn is_letter(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Letter
}

/// `s.toLowerCase().replace(/[^\p{L}]/gu, '')`.
pub(crate) fn letters_lowercase(s: &str) -> String {
    s.to_lowercase().chars().filter(|&c| is_letter(c)).collect()
}

/// `Number.prototype.toFixed(2)`: exact ties round away from zero, where Rust's
/// formatter rounds them to even (`0.125` → `0.13`, not `0.12`).
pub(crate) fn js_to_fixed_2(v: f64) -> String {
    let scaled = v * 100.0;
    // Ties need a dyadic value: a multiple of 1/8 whose hundredfold ends in .5.
    #[expect(clippy::float_cmp, reason = "exact tie detection")]
    let is_exact_tie = (v * 8.0).fract() == 0.0 && scaled.fract().abs() == 0.5;
    if is_exact_tie {
        format!("{:.2}", (scaled + scaled.signum() * 0.5) / 100.0)
    } else {
        format!("{v:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_follows_javascript() {
        assert_eq!(js_trim("\u{feff} Coal Tower\u{3000}\n"), "Coal Tower");
        assert_eq!(js_trim("\u{85}x"), "\u{85}x");
    }

    #[test]
    fn letters_are_general_category_l() {
        assert_eq!(letters_lowercase("CONTINUE|"), "continue");
        assert_eq!(letters_lowercase("DEVAM ET"), "devamet");
        assert_eq!(letters_lowercase("165 454"), "");
        // Thai vowel signs are marks (Mn), not letters.
        assert!(!is_letter('\u{e34}'));
        assert!(is_letter('続'));
    }

    #[test]
    fn to_fixed_rounds_ties_up() {
        assert_eq!(js_to_fixed_2(0.99), "0.99");
        assert_eq!(js_to_fixed_2(1.0), "1.00");
        assert_eq!(js_to_fixed_2(0.125), "0.13");
        assert_eq!(js_to_fixed_2(0.375), "0.38");
        assert_eq!(js_to_fixed_2(f64::from(0.97_f32)), "0.97");
    }
}
