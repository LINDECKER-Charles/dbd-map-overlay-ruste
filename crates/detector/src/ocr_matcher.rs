//! OCR lines → `{realm, map}` (upstream `ocr-matcher.js`).
//!
//! Strategies, in order, per candidate: exact name, folded name, folded
//! substring (first hit in table order), fuzzy realm, fuzzy folded name.
//! Thresholds are in UTF-16 code units, as upstream measured them.

use dbd_core::names::js_len;
use dbd_core::{fold_name, levenshtein};
use indexmap::{IndexMap, IndexSet};

use crate::name_index::{NameIndex, lower_trim};
use crate::ports::OcrLine;
use crate::realm_keys::RealmKeys;
use crate::text::js_trim;

/// OCR lines of at most this many UTF-16 units are noise and never matched.
const MIN_LINE_LEN_EXCLUSIVE: usize = 3;
const NORMALIZED_MIN_LEN_EXCLUSIVE: usize = 2;
const SUBSTRING_MIN_LEN: usize = 5;
const FUZZY_REALM_MIN_LEN: usize = 4;
const FUZZY_NAME_MIN_LEN: usize = 6;
const FUZZY_DISTANCE_FACTOR: f64 = 0.18;
const FUZZY_MIN_DISTANCE: usize = 2;
/// Map names wrapped by OCR are rejoined from up to this many consecutive lines.
const MAX_JOINED_LINES: usize = 3;

/// A recognised loading-screen title. Only a map is ever reported; the realm
/// is context read along the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapMatch {
    /// English realm key, or the lowercase realm name when the realm was only
    /// known from a folder name.
    pub realm: Option<String>,
    pub map: String,
}

impl MapMatch {
    pub fn new(realm: Option<&str>, map: &str) -> Self {
        Self {
            realm: realm.map(str::to_owned),
            map: map.to_owned(),
        }
    }

    /// `Realm/Map`, or `Map` alone without a realm.
    pub fn detection_key(&self) -> String {
        match &self.realm {
            Some(realm) => format!("{realm}/{}", self.map),
            None => self.map.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Realm,
    Map,
}

#[derive(Debug)]
struct Hit {
    key: String,
    kind: Kind,
}

/// Matches OCR lines against the game names. The realm set is shared: see [`RealmKeys`].
#[derive(Debug, Clone)]
pub struct OcrMatcher {
    reverse: IndexMap<String, String>,
    normalized: IndexMap<String, String>,
    realms: RealmKeys,
}

impl OcrMatcher {
    /// `reverse`: lowercase name → English key; `normalized`: folded name → English key.
    pub fn new(reverse: IndexMap<String, String>, normalized: IndexMap<String, String>, realms: RealmKeys) -> Self {
        Self {
            reverse,
            normalized,
            realms,
        }
    }

    pub fn from_index(index: &NameIndex, realms: RealmKeys) -> Self {
        Self::new(index.reverse.clone(), index.normalized.clone(), realms)
    }

    /// Upstream `_recognizeMapText` after OCR: trims the lines, drops the ones of
    /// 3 UTF-16 units or fewer, then [`Self::match_lines`].
    pub fn match_ocr_lines(&self, lines: &[OcrLine]) -> Option<MapMatch> {
        let lines = title_lines(lines);
        if lines.is_empty() {
            return None;
        }
        self.match_lines(&lines)
    }

    /// Finds the first map named in `lines` and the first realm seen alongside.
    /// A realm alone is never returned: a realm holds several maps.
    pub fn match_lines<S: AsRef<str>>(&self, lines: &[S]) -> Option<MapMatch> {
        let realms = self.realms.read();
        let mut realm: Option<String> = None;
        let mut map: Option<String> = None;

        for line in lines {
            let Some(hit) = self.try_match(line.as_ref(), &realms) else {
                continue;
            };
            match hit.kind {
                Kind::Map if map.is_none() => map = Some(hit.key),
                Kind::Realm if realm.is_none() => realm = Some(hit.key),
                _ => {}
            }
        }
        if let Some(map) = map {
            return Some(MapMatch { realm, map });
        }

        // Pass 2: a map name the OCR split over 2-3 lines.
        for i in 0..lines.len().saturating_sub(1) {
            for n in 2..=MAX_JOINED_LINES.min(lines.len() - i) {
                let chunk: Vec<String> = lines[i..i + n].iter().map(|l| lower_trim(l.as_ref())).collect();
                for joined in [chunk.concat(), chunk.join(" ")] {
                    match self.try_match(&joined, &realms) {
                        Some(Hit { key, kind: Kind::Map }) => return Some(MapMatch { realm, map: key }),
                        Some(Hit { key, kind: Kind::Realm }) if realm.is_none() => realm = Some(key),
                        _ => {}
                    }
                }
            }
        }
        None
    }

    fn try_match(&self, candidate: &str, realms: &IndexSet<String>) -> Option<Hit> {
        let classify = |key: String| {
            let kind = if realms.contains(&key.to_lowercase()) {
                Kind::Realm
            } else {
                Kind::Map
            };
            Hit { key, kind }
        };
        let raw = lower_trim(candidate);

        if let Some(exact) = self.reverse.get(&raw).filter(|k| !k.is_empty()) {
            return Some(classify(exact.clone()));
        }

        let norm = fold_name(&raw);
        let norm_len = js_len(&norm);
        if norm_len > NORMALIZED_MIN_LEN_EXCLUSIVE
            && let Some(key) = self.normalized.get(&norm).filter(|k| !k.is_empty())
        {
            return Some(classify(key.clone()));
        }

        if norm_len >= SUBSTRING_MIN_LEN
            && let Some((_, key)) = self.normalized.iter().find(|(name, _)| name.contains(&norm))
        {
            return Some(classify(key.clone()));
        }

        let raw_len = js_len(&raw);
        if raw_len >= FUZZY_REALM_MIN_LEN {
            if let Some(realm) = fuzzy_best(&raw, realms.iter().map(|r| (r.as_str(), r.as_str())), false) {
                let key = self.reverse.get(realm).map_or(realm, String::as_str);
                return Some(classify(key.to_owned()));
            }
            if raw_len >= FUZZY_NAME_MIN_LEN {
                let probe = if norm_len > NORMALIZED_MIN_LEN_EXCLUSIVE {
                    &norm
                } else {
                    &raw
                };
                let names = self.normalized.iter().map(|(name, key)| (name.as_str(), key.as_str()));
                if let Some(key) = fuzzy_best(probe, names, true) {
                    return Some(classify(key.to_owned()));
                }
            }
        }
        None
    }
}

/// Value of the closest `(name, value)` within `max(2, ⌊len·0.18⌋)` edits of
/// `probe`; the first one wins ties. `length_prefilter` skips names whose
/// length alone exceeds the budget (upstream `_fuzzyMatchI18n` only).
fn fuzzy_best<'a>(
    probe: &str,
    candidates: impl Iterator<Item = (&'a str, &'a str)>,
    length_prefilter: bool,
) -> Option<&'a str> {
    let probe_len = js_len(probe);
    let max_dist = ((probe_len as f64 * FUZZY_DISTANCE_FACTOR).floor() as usize).max(FUZZY_MIN_DISTANCE);
    let mut best: Option<(&str, usize)> = None;
    for (name, value) in candidates {
        if length_prefilter && js_len(name).abs_diff(probe_len) > max_dist {
            continue;
        }
        let dist = levenshtein(probe, name);
        if dist <= max_dist && best.is_none_or(|(_, d)| dist < d) {
            best = Some((value, dist));
        }
    }
    best.map(|(value, _)| value)
}

/// Trimmed OCR lines longer than 3 UTF-16 units, in reading order.
pub fn title_lines(lines: &[OcrLine]) -> Vec<&str> {
    lines
        .iter()
        .map(|l| js_trim(&l.text))
        .filter(|t| js_len(t) > MIN_LINE_LEN_EXCLUSIVE)
        .collect()
}

#[cfg(test)]
mod tests;
