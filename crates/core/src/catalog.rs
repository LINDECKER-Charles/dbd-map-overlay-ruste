//! The local map catalogue: synced artist maps and user custom maps, grouped
//! Creator → Realm → maps, with the gallery search.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::matcher::{CreatorFallback, PathLookup, find_closest_map_match};
use crate::names::{fold_name, levenshtein};
use crate::path::{MapPath, parse_map_path};

/// Where a map file lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MapSource {
    /// Synced from the artists' catalogue (`<data>/photo`).
    Photo,
    /// Imported by the user (`<data>/custom`).
    Custom,
}

/// One map file of the catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapEntry {
    /// Path relative to its source folder, `/`-separated with a leading `/`.
    pub path: String,
    pub source: MapSource,
    pub creator: String,
    pub realm: String,
    /// File name with extension.
    pub map: String,
    /// File name without extension.
    pub base: String,
}

impl MapEntry {
    /// `Creator/Realm/Map.ext`, the key used by hotkeys, Stream Deck and the matcher.
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.creator, self.realm, self.map)
    }
}

/// Normalises a stored path to `/Creator/Realm/Map.ext`.
pub fn normalize_path(path: &str) -> String {
    format!("/{}", path.replace('\\', "/").trim_start_matches('/'))
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: Vec<MapEntry>,
    lookup: PathLookup,
    /// Entry index by key, for `entry_by_key`.
    by_key: IndexMap<String, usize>,
}

impl Catalog {
    /// Builds the catalogue. Custom maps come first: their keys
    /// (`Custom/Custom/x`) never collide with synced ones, and order breaks
    /// matcher ties.
    pub fn new(custom: impl IntoIterator<Item = String>, photos: impl IntoIterator<Item = String>) -> Self {
        let mut catalog = Self::default();
        let sources = custom
            .into_iter()
            .map(|p| (p, MapSource::Custom))
            .chain(photos.into_iter().map(|p| (p, MapSource::Photo)));
        for (path, source) in sources {
            let path = normalize_path(&path);
            let Some(MapPath {
                creator,
                realm,
                map,
                base,
            }) = parse_map_path(&path)
            else {
                continue;
            };
            let entry = MapEntry {
                path,
                source,
                creator,
                realm,
                map,
                base,
            };
            let key = entry.key();
            catalog.lookup.insert(key.clone(), entry.path.clone());
            catalog.by_key.insert(key, catalog.entries.len());
            catalog.entries.push(entry);
        }
        catalog
    }

    pub fn entries(&self) -> &[MapEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn lookup(&self) -> &PathLookup {
        &self.lookup
    }

    /// Creators in catalogue order.
    pub fn creators(&self) -> Vec<&str> {
        let mut seen = indexmap::IndexSet::new();
        for e in &self.entries {
            seen.insert(e.creator.as_str());
        }
        seen.into_iter().collect()
    }

    /// Creator → Realm → entries, in catalogue order.
    pub fn grouped(&self) -> IndexMap<&str, IndexMap<&str, Vec<&MapEntry>>> {
        let mut groups: IndexMap<&str, IndexMap<&str, Vec<&MapEntry>>> = IndexMap::new();
        for e in &self.entries {
            groups
                .entry(e.creator.as_str())
                .or_default()
                .entry(e.realm.as_str())
                .or_default()
                .push(e);
        }
        groups
    }

    /// Entry of an exact `Creator/Realm/Map.ext` key.
    pub fn entry_by_key(&self, key: &str) -> Option<&MapEntry> {
        self.by_key.get(key).map(|&i| &self.entries[i])
    }

    pub fn entry_by_path(&self, path: &str) -> Option<&MapEntry> {
        let path = normalize_path(path);
        self.entries.iter().find(|e| e.path == path)
    }

    /// Resolves a detector key or a full key to an entry (see [`find_closest_map_match`]).
    pub fn find_closest(&self, map_key: &str, preferred_creator: &str, fallback: CreatorFallback) -> Option<&MapEntry> {
        let path = find_closest_map_match(map_key, &self.lookup, preferred_creator, fallback)?;
        self.entries.iter().find(|e| e.path == path)
    }

    /// Gallery search: entries whose map + realm contain the folded query come
    /// first in catalogue order, then fuzzy hits by growing edit distance.
    /// An empty query returns every entry of the matching creators.
    pub fn search(&self, query: &str, creator: &str) -> Vec<&MapEntry> {
        let creator_lower = creator.to_lowercase();
        let folded_query = fold_name(query);
        let query_tokens: Vec<&str> = folded_query.split(' ').filter(|t| !t.is_empty()).collect();
        let fuzzy = !query_tokens.is_empty();

        let mut matches: Vec<(&MapEntry, usize)> = Vec::new();
        for realms in self
            .grouped()
            .into_iter()
            .filter(|(cr, _)| creator.is_empty() || cr.to_lowercase().contains(&creator_lower))
            .map(|(_, realms)| realms)
        {
            for (realm, maps) in realms {
                for entry in maps {
                    let direct = !fuzzy || fold_name(&format!("{} {realm}", entry.map)).contains(&folded_query);
                    let score = if direct {
                        0
                    } else {
                        let base = if entry.base.is_empty() { &entry.map } else { &entry.base };
                        let candidates: Vec<String> = fold_tokens(base).chain(fold_tokens(realm)).collect();
                        match fuzzy_token_score(&query_tokens, &candidates) {
                            Some(s) => s,
                            None => continue,
                        }
                    };
                    matches.push((entry, score));
                }
            }
        }
        matches.sort_by_key(|(_, score)| *score);
        matches.into_iter().map(|(e, _)| e).collect()
    }
}

fn fold_tokens(s: &str) -> impl Iterator<Item = String> {
    fold_name(s)
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter()
}

/// Every query token must approximately match a candidate token; the penalty
/// grows with edit distance. `None` when a token is too short or too far.
fn fuzzy_token_score(query_tokens: &[&str], candidates: &[String]) -> Option<usize> {
    let mut total = 0;
    for qt in query_tokens {
        if qt.len() < 2 {
            return None;
        }
        let best = candidates
            .iter()
            .filter_map(|ct| {
                if ct == qt {
                    Some(0)
                } else if ct.len() >= 3 && (ct.starts_with(qt) || (qt.len() >= 3 && qt.starts_with(ct.as_str()))) {
                    Some(1)
                } else {
                    let allowed = 2.max(qt.len().max(ct.len()) * 3 / 10);
                    let d = levenshtein(qt, ct);
                    (d <= allowed).then_some(d)
                }
            })
            .min()?;
        total += best;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        Catalog::new(
            ["/My Map.png".to_owned()],
            [
                "\\SamoelColt\\The Macmillan Estate\\Coal Tower.jpg",
                "/SamoelColt/The Macmillan Estate/Shelter Woods.jpg",
                "/Hens333/Coldwind Farm/Rancid Abbatoir.webp",
                "/Hens333/Autohaven Wreckers/Blood Lodge.webp",
                "/EagerFace/The MacMillan Estate/Coal Tower.jpg",
            ]
            .map(str::to_owned),
        )
    }

    fn names(hits: &[&MapEntry]) -> Vec<String> {
        hits.iter().map(|e| format!("{}/{}", e.creator, e.base)).collect()
    }

    #[test]
    fn builds_custom_first_and_normalises_paths() {
        let c = catalog();
        assert_eq!(c.creators(), vec!["Custom", "SamoelColt", "Hens333", "EagerFace"]);
        let custom = c.entry_by_key("Custom/Custom/My Map.png").unwrap();
        assert_eq!(custom.source, MapSource::Custom);
        assert_eq!(c.entries()[1].path, "/SamoelColt/The Macmillan Estate/Coal Tower.jpg");
    }

    #[test]
    fn empty_query_lists_everything_in_catalogue_order() {
        assert_eq!(catalog().search("", "").len(), 6);
        assert_eq!(
            names(&catalog().search("", "hens")),
            vec!["Hens333/Rancid Abbatoir", "Hens333/Blood Lodge"]
        );
    }

    #[test]
    fn substring_hits_rank_before_fuzzy_ones() {
        let c = catalog();
        assert_eq!(
            names(&c.search("coal", "")),
            vec!["SamoelColt/Coal Tower", "EagerFace/Coal Tower"]
        );
        assert_eq!(
            names(&c.search("macmillan", "samoel")),
            vec!["SamoelColt/Coal Tower", "SamoelColt/Shelter Woods"]
        );
    }

    #[test]
    fn misspelled_queries_still_find_maps() {
        let c = catalog();
        assert_eq!(names(&c.search("rancid abattoir", "")), vec!["Hens333/Rancid Abbatoir"]);
        assert_eq!(names(&c.search("blod lodge", "")), vec!["Hens333/Blood Lodge"]);
        assert!(
            c.search("x", "").is_empty(),
            "one-letter tokens are too weak for fuzzy search"
        );
    }

    #[test]
    fn find_closest_returns_the_entry() {
        let c = catalog();
        let e = c
            .find_closest("The MacMillan Estate/Coal Tower", "EagerFace", CreatorFallback::Allowed)
            .unwrap();
        assert_eq!(e.creator, "EagerFace");
    }
}
