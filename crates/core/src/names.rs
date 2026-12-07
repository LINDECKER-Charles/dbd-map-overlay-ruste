//! Map-name folding, canonicalisation and edit distance.
//!
//! Single source of name normalisation for the matcher, the OCR matcher and
//! the catalogue search (upstream rule: never re-implement folding elsewhere).

use unicode_normalization::UnicodeNormalization;

/// Folds a name to `[a-z0-9 ]`: accents and apostrophes dropped, any other
/// run of characters collapsed to one space, trimmed.
///
/// `Léry's Memorial Institute` → `lerys memorial institute`. Non-Latin
/// scripts fold to nothing (`日本語` → `""`). Apostrophes are removed before
/// separators are collapsed, so `don't` → `dont`, not `don t`; U+2018 is not
/// an apostrophe here and becomes a separator, as upstream.
pub fn fold_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut separator = false;
    for c in s.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)) {
        for c in c.to_lowercase() {
            match c {
                '\'' | '`' | '\u{b4}' | '\u{2019}' => {}
                'a'..='z' | '0'..='9' => {
                    if separator && !out.is_empty() {
                        out.push(' ');
                    }
                    separator = false;
                    out.push(c);
                }
                _ => separator = true,
            }
        }
    }
    out
}

/// Classic Levenshtein distance (insert, delete, substitute; no transposition).
pub fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut row = vec![0; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            row[j + 1] = if ca == *cb {
                prev[j]
            } else {
                1 + prev[j].min(prev[j + 1]).min(row[j])
            };
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()]
}

/// Length in UTF-16 code units, the unit JavaScript thresholds were tuned on.
pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Canonical form of a map (or realm) file name, used to compare artists' layouts.
///
/// `Coal Tower 1 - Istari` / `The Pale Rose` / `The Game (2)` / `Wreckers' Yard`
/// → `coal tower` / `pale rose` / `game` / `wreckers yard`. Steps, in order:
/// cut at the first ` - ` (creator suffix), drop parenthesised parts (floors),
/// fold, drop standalone `eu`/`na`/numbers, drop a leading `the `.
pub fn canonical_map_name(file_base: &str) -> String {
    let mut name = file_base.trim();
    if let Some(cut) = find_spaced_dash(name) {
        name = name[..cut].trim();
    }
    let folded = fold_name(&remove_parenthesised(name));
    let joined = folded
        .split(' ')
        .filter(|t| !t.is_empty() && !is_region_or_number(t))
        .collect::<Vec<_>>()
        .join(" ");
    match joined.strip_prefix("the ") {
        Some(rest) => rest.to_owned(),
        None => joined,
    }
}

/// How "noisy" a file name is; lower wins ties between equally scored files.
/// `The Game.png` beats `The Game 1 (Upper Floor).png`.
pub fn cleanliness(file_base: &str) -> f64 {
    let mut n = js_len(file_base) as f64 / 1000.0;
    if has_parenthesised(file_base) {
        n += 2.0;
    }
    if file_base.bytes().any(|b| b.is_ascii_digit()) {
        n += 1.0;
    }
    if has_ascii_word_ci(file_base, "eu") || has_ascii_word_ci(file_base, "na") {
        n += 1.0;
    }
    if has_single_spaced_dash(file_base) {
        n += 0.5;
    }
    n
}

fn is_region_or_number(token: &str) -> bool {
    token == "eu" || token == "na" || token.bytes().all(|b| b.is_ascii_digit())
}

/// Byte index of the first `\s+-\s+` match.
fn find_spaced_dash(s: &str) -> Option<usize> {
    s.char_indices().find_map(|(i, c)| {
        if !c.is_whitespace() {
            return None;
        }
        let mut rest = s[i..].chars().skip_while(|c| c.is_whitespace());
        (rest.next() == Some('-') && rest.next().is_some_and(char::is_whitespace)).then_some(i)
    })
}

/// `/\s-\s/`
fn has_single_spaced_dash(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    chars
        .windows(3)
        .any(|w| w[0].is_whitespace() && w[1] == '-' && w[2].is_whitespace())
}

/// Replaces every `(...)` group with a space (`/\([^)]*\)/g`).
fn remove_parenthesised(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push(' ');
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn has_parenthesised(s: &str) -> bool {
    s.find('(').is_some_and(|open| s[open..].contains(')'))
}

/// Case-insensitive ASCII whole-word search with JavaScript's ASCII `\b`.
fn has_ascii_word_ci(s: &str, word: &str) -> bool {
    let bytes = s.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    (0..bytes.len().saturating_sub(word.len() - 1)).any(|i| {
        bytes[i..i + word.len()].eq_ignore_ascii_case(word.as_bytes())
            && (i == 0 || !is_word(bytes[i - 1]))
            && bytes.get(i + word.len()).is_none_or(|b| !is_word(*b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_strips_accents_apostrophes_and_punctuation() {
        assert_eq!(fold_name("Léry's Memorial Institute"), "lerys memorial institute");
        assert_eq!(fold_name("The Decimated Borgo"), "the decimated borgo");
        assert_eq!(fold_name("Disturbed Ward"), "disturbed ward");
        assert_eq!(fold_name("Azarov’s Resting Place"), "azarovs resting place");
        assert_eq!(
            fold_name("  Midwich  Elementary  School (Lower Floor) "),
            "midwich elementary school lower floor"
        );
        assert_eq!(fold_name("don't"), "dont");
        assert_eq!(fold_name("l\u{2018}a"), "l a");
        assert_eq!(fold_name("İstanbul"), "istanbul");
        assert_eq!(fold_name("日本語"), "");
        assert_eq!(fold_name("Ωmega"), "mega");
        assert_eq!(fold_name(""), "");
    }

    #[test]
    fn levenshtein_is_plain_edit_distance() {
        assert_eq!(levenshtein("", ""), 0);
        assert_eq!(levenshtein("abc", ""), 3);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("ab", "ba"), 2);
        assert_eq!(levenshtein("rancid abbatoir", "rancid abattoir"), 2);
    }

    #[test]
    fn canonical_name_drops_creator_suffixes_floors_regions_and_the() {
        assert_eq!(canonical_map_name("Coal Tower 1 - Istari"), "coal tower");
        assert_eq!(canonical_map_name("The Pale Rose"), "pale rose");
        assert_eq!(canonical_map_name("The Game (2)"), "game");
        assert_eq!(canonical_map_name("Wreckers' Yard"), "wreckers yard");
        assert_eq!(canonical_map_name("Dead Dawg Saloon EU - Istari"), "dead dawg saloon");
        assert_eq!(canonical_map_name("Coal-Tower"), "coal tower");
        assert_eq!(canonical_map_name("Apollo 11 Base"), "apollo base");
        assert_eq!(canonical_map_name("Macmillan Estate I"), "macmillan estate i");
        assert_eq!(canonical_map_name("The"), "the");
        assert_eq!(canonical_map_name("The EU"), "the");
        assert_eq!(canonical_map_name("NA"), "");
        assert_eq!(canonical_map_name("(only)"), "");
        assert_eq!(canonical_map_name("a -b - c"), "a b");
    }

    #[test]
    fn cleanliness_penalises_floors_digits_regions_and_suffixes() {
        assert!((cleanliness("The Game") - 0.008).abs() < 1e-9);
        assert!((cleanliness("The Game 1 (Upper Floor)") - (24.0 / 1000.0 + 3.0)).abs() < 1e-9);
        assert!((cleanliness("Dead Dawg Saloon EU - Istari") - (28.0 / 1000.0 + 1.5)).abs() < 1e-9);
        assert!((cleanliness("Neutral") - 0.007).abs() < 1e-9);
        assert!(
            (cleanliness("Europe") - 0.006).abs() < 1e-9,
            "eu inside a word is not a region"
        );
    }
}
