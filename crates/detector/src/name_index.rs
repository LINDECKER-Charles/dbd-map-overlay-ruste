//! Lookup tables from game names to English keys (upstream `MapDetector._loadI18n`).

use dbd_core::fold_name;
use dbd_core::game_names::{CONTINUE_KEY, GameNames};
use dbd_core::names::js_len;
use indexmap::{IndexMap, IndexSet};

use crate::text::js_trim;

/// Every printed game name, in every language, mapped to its English key.
///
/// Insertion order is load-bearing: the matcher returns the first substring or
/// fuzzy hit in table order, as upstream iterated its JS `Map`s.
#[derive(Debug, Clone, Default)]
pub struct NameIndex {
    /// Lowercased, trimmed name (localised or English) → English key. Later
    /// tables overwrite the value but keep the slot (JS `Map.set`).
    pub reverse: IndexMap<String, String>,
    /// Folded name ([`fold_name`], more than 2 UTF-16 units) → English key;
    /// the first writer wins. Non-Latin scripts fold to nothing and are only
    /// reachable through [`NameIndex::reverse`].
    pub normalized: IndexMap<String, String>,
    /// Lowercased, trimmed `CONTINUE` button labels, all languages.
    pub continue_keywords: IndexSet<String>,
    /// Every English key, [`CONTINUE_KEY`] included.
    pub english_keys: IndexSet<String>,
}

impl NameIndex {
    /// Indexes the bundled tables in their deterministic order.
    pub fn build(names: &GameNames) -> Self {
        let mut index = Self::default();
        for table in names.languages() {
            for (english, localized) in &table.names {
                index.insert(english, localized);
            }
        }
        index
    }

    /// Adds one `English key → printed name` entry.
    pub fn insert(&mut self, english: &str, localized: &str) {
        self.english_keys.insert(english.to_owned());
        if english == CONTINUE_KEY {
            self.continue_keywords.insert(lower_trim(localized));
            return;
        }
        self.reverse.insert(lower_trim(localized), english.to_owned());
        self.reverse.insert(lower_trim(english), english.to_owned());
        for folded in [fold_name(localized), fold_name(english)] {
            if js_len(&folded) > 2 {
                self.normalized.entry(folded).or_insert_with(|| english.to_owned());
            }
        }
    }
}

pub(crate) fn lower_trim(s: &str) -> String {
    js_trim(&s.to_lowercase()).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_every_language_and_collects_continue_labels() {
        let index = NameIndex::build(&GameNames::bundled());
        assert_eq!(index.english_keys.len(), 67);
        assert_eq!(
            index.reverse.get("entrepôt de charbon").map(String::as_str),
            Some("Coal Tower")
        );
        assert_eq!(index.reverse.get("coal tower").map(String::as_str), Some("Coal Tower"));
        assert_eq!(
            index.normalized.get("entrepot de charbon").map(String::as_str),
            Some("Coal Tower")
        );
        assert!(!index.reverse.contains_key("button_continue"));
        for label in [
            "continue",
            "fortfahren",
            "continuer",
            "continuar",
            "продолжить",
            "继续",
            "繼續",
            "devam et",
        ] {
            assert!(index.continue_keywords.contains(label), "{label}");
        }
        // Non-Latin names fold to (almost) nothing and stay out of the folded table.
        assert!(index.normalized.keys().all(|k| js_len(k) > 2));
    }

    #[test]
    fn reverse_keeps_the_first_slot_and_normalized_the_first_writer() {
        let mut index = NameIndex::default();
        index.insert("A Map", "Shared Name");
        index.insert("B Map", "Shared Name");
        assert_eq!(index.reverse.get_index_of("shared name"), Some(0));
        assert_eq!(index.reverse["shared name"], "B Map");
        assert_eq!(index.normalized["shared name"], "A Map");
    }
}
