//! Formatting shared by every view: numbers, times, names. One formatter per
//! kind of value, so a date never reads two ways.

use dbd_core::fold_name;
use dbd_core::settings::UiLanguage;

use crate::i18n::{Strings, html_lang};

pub fn group_digits(value: u64, separator: char) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

pub fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

/// `14:05`, in the interface language.
pub fn clock(at_ms: u64, lang: UiLanguage) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at_ms as f64));
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &"hour".into(), &"2-digit".into());
    let _ = js_sys::Reflect::set(&options, &"minute".into(), &"2-digit".into());
    date.to_locale_time_string_with_options(html_lang(lang), &options)
        .as_string()
        .unwrap_or_default()
}

/// « il y a 12 s » up to an hour, then the clock time.
pub fn ago(at_ms: u64, now: u64, lang: UiLanguage, t: &Strings) -> String {
    let seconds = now.saturating_sub(at_ms) / 1000;
    match seconds {
        0..=4 => t.ago_now.to_owned(),
        5..=59 => (t.ago_seconds)(seconds),
        60..=3599 => (t.ago_minutes)(seconds / 60),
        _ => (t.at_time)(&clock(at_ms, lang)),
    }
}

pub fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// File name without extension.
pub fn file_stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).trim()
}

/// A custom map name as the backend will store it: no path separators or dots.
pub fn safe_map_name(name: &str) -> String {
    name.replace(['/', '\\', '.'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bundled realm banner (`assets/realms/<slug>.webp`) for a realm folder name,
/// keyed on the folded name so spelling variants share it.
pub fn realm_banner(realm: &str) -> Option<&'static str> {
    let folded = fold_name(realm);
    let slug = match folded.as_str() {
        "autohaven wreckers" => "autohaven-wreckers",
        "backwater swamp" => "backwater-swamp",
        "coldwind farm" => "coldwind-farm",
        "crotus prenn asylum" | "disturbed ward" => "crotus-prenn-asylum",
        "dvarka deepwood" => "dvarka-deepwood",
        "forsaken boneyard" => "forsaken-boneyard",
        "gideon meat plant" => "gideon-meat-plant",
        "grave of glenvale" => "grave-of-glenvale",
        "hawkins national laboratory" => "hawkins-national-laboratory",
        "lerys memorial institute" => "lerys-memorial-institute",
        "ormond" => "ormond",
        "raccoon city" => "raccoon-city",
        "red forest" => "red-forest",
        "silent hill" => "silent-hill",
        "springwood" => "springwood",
        "the decimated borgo" => "the-decimated-borgo",
        "the macmillan estate" | "macmillan estate i" | "macmillan estate ii" => "the-macmillan-estate",
        "withered isle" => "withered-isle",
        "yamaoka estate" => "yamaoka-estate",
        _ => return None,
    };
    Some(slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_grouped_by_three() {
        assert_eq!(group_digits(1116, ' '), "1 116");
        assert_eq!(group_digits(12, ','), "12");
        assert_eq!(group_digits(1_234_567, ','), "1,234,567");
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(file_stem("My map.final.png"), "My map.final");
        assert_eq!(safe_map_name(" a/b\\c.d  "), "a b c d");
        assert_eq!(
            realm_banner("Léry's Memorial Institute"),
            realm_banner("Lery's Memorial Institute")
        );
        assert_eq!(realm_banner("Haddonfield"), None);
    }
}
