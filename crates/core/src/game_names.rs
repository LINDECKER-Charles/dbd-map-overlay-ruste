//! Realm and map names as the game prints them in its 15 languages, keyed by
//! the English name. Used to recognise loading-screen titles whatever the
//! game language, and to show localised names in the UI.

use indexmap::IndexMap;

/// Key of the end-of-match "CONTINUE" button label in every table.
pub const CONTINUE_KEY: &str = "BUTTON_Continue";

/// Bundled tables, in byte order of their file names (deterministic; upstream
/// relied on `readdir` order). Order matters: on collisions the matcher keeps
/// the first or last writer, as upstream.
const BUNDLED: &[(&str, &str)] = &[
    ("de", include_str!("../data/i18n/de.json")),
    ("en", include_str!("../data/i18n/en.json")),
    ("es-MX", include_str!("../data/i18n/es-MX.json")),
    ("es", include_str!("../data/i18n/es.json")),
    ("fr", include_str!("../data/i18n/fr.json")),
    ("it", include_str!("../data/i18n/it.json")),
    ("ja", include_str!("../data/i18n/ja.json")),
    ("ko", include_str!("../data/i18n/ko.json")),
    ("pl", include_str!("../data/i18n/pl.json")),
    ("pt-BR", include_str!("../data/i18n/pt-BR.json")),
    ("ru", include_str!("../data/i18n/ru.json")),
    ("th", include_str!("../data/i18n/th.json")),
    ("tr", include_str!("../data/i18n/tr.json")),
    ("zh-Hans", include_str!("../data/i18n/zh-Hans.json")),
    ("zh-Hant", include_str!("../data/i18n/zh-Hant.json")),
];

/// One language: English name → name printed by the game.
#[derive(Debug, Clone)]
pub struct LanguageTable {
    pub code: &'static str,
    pub names: IndexMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct GameNames {
    languages: Vec<LanguageTable>,
}

impl GameNames {
    /// The tables shipped with the app.
    pub fn bundled() -> Self {
        let languages = BUNDLED
            .iter()
            .map(|(code, json)| LanguageTable {
                code,
                names: serde_json::from_str(json.trim_start_matches('\u{feff}'))
                    .unwrap_or_else(|e| panic!("bundled game names {code}.json are invalid: {e}")),
            })
            .collect();
        Self { languages }
    }

    pub fn languages(&self) -> &[LanguageTable] {
        &self.languages
    }

    /// Every English key (realms, maps and [`CONTINUE_KEY`]), deduplicated in table order.
    pub fn english_keys(&self) -> impl Iterator<Item = &str> {
        let mut seen = indexmap::IndexSet::new();
        for table in &self.languages {
            for key in table.names.keys() {
                seen.insert(key.as_str());
            }
        }
        seen.into_iter()
    }

    /// Name of `english` as printed by the game in `lang`, if known.
    pub fn localized(&self, english: &str, lang: &str) -> Option<&str> {
        self.languages
            .iter()
            .find(|t| t.code.eq_ignore_ascii_case(lang))
            .and_then(|t| t.names.get(english))
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_has_the_same_67_keys() {
        let names = GameNames::bundled();
        assert_eq!(names.languages().len(), 15);
        let en: Vec<&String> = names.languages()[1].names.keys().collect();
        assert_eq!(en.len(), 67);
        for table in names.languages() {
            let keys: Vec<&String> = table.names.keys().collect();
            assert_eq!(keys, en, "{} keys differ", table.code);
        }
        assert_eq!(names.english_keys().count(), 67);
    }

    #[test]
    fn localized_names_resolve() {
        let names = GameNames::bundled();
        assert_eq!(names.localized(CONTINUE_KEY, "fr"), Some("CONTINUER"));
        assert_eq!(names.localized("Coal Tower", "fr"), Some("Entrepôt de charbon"));
        assert_eq!(names.localized(CONTINUE_KEY, "zh-hans"), Some("继续"));
        assert_eq!(names.localized("Nope", "fr"), None);
    }
}
