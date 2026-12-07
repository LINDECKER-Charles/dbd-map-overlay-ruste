//! Resolves a detector key (`Realm/Map`) or a full `Creator/Realm/Map` key to a
//! file of the catalogue, preferring one creator.
//!
//! Artist folders disagree on punctuation, accents, suffixes, leading "The",
//! parenthesised floors, and sometimes swap realm and map in the path
//! (`Wreckers' Yard` vs `Wreckers Yard - Istari`, `Macmillan Estate I`,
//! `Disturbed Ward/Crotus Prenn Asylum.jpg`). After exact and substring hits the
//! closest canonical map name wins. Port of upstream `map-match.js`.

use indexmap::IndexMap;

use crate::names::{canonical_map_name, cleanliness, fold_name, levenshtein};
use crate::path::{dest_realm_name, file_base_name, split_realm_map, strip_extension};

/// `Creator/Realm/Map.ext` → file path, in catalogue order.
///
/// Insertion order is meaningful: on equal scores the first key wins.
pub type PathLookup = IndexMap<String, String>;

/// Whether a match may leave the preferred creator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreatorFallback {
    /// Search every creator when the preferred one has no copy (detector, lobby, hotkeys).
    Allowed,
    /// Never substitute another artist's file (the user just picked a creator).
    Forbidden,
}

/// Finds the file for `map_key`, searching `preferred_creator` first.
///
/// Strategies, in order: exact key, substring of the folded key, closest
/// canonical map name, then realm/map swapped folders or a unique file of the
/// realm. Returns the lookup *value* (the file path).
pub fn find_closest_map_match<'a>(
    map_key: &str,
    lookup: &'a PathLookup,
    preferred_creator: &str,
    fallback: CreatorFallback,
) -> Option<&'a str> {
    let normalized_key = map_key.replace('\\', "/").trim().to_lowercase();
    if normalized_key.is_empty() || lookup.is_empty() {
        return None;
    }
    let preferred = preferred_creator.trim().to_lowercase();
    let (realm, map_name) = split_realm_map(&normalized_key);
    let folded_key = fold_name(&normalized_key);

    let search = |keys: &[&'a str]| -> Option<&'a str> {
        if let Some(k) = keys.iter().find(|k| fold_name(strip_extension(k)) == folded_key) {
            return lookup.get(*k).map(String::as_str);
        }
        if let Some(k) = keys.iter().find(|k| fold_name(k).contains(&folded_key)) {
            return lookup.get(*k).map(String::as_str);
        }
        pick_best_key(keys, lookup, &map_name)
            .or_else(|| match_by_realm_swap_or_unique(keys, lookup, &realm, &map_name))
    };

    let all_keys: Vec<&str> = lookup.keys().map(String::as_str).collect();
    if !preferred.is_empty() {
        let prefix = format!("{preferred}/");
        let in_preferred: Vec<&str> = all_keys
            .iter()
            .copied()
            .filter(|k| k.to_lowercase().starts_with(&prefix))
            .collect();
        if let Some(hit) = search(&in_preferred) {
            return Some(hit);
        }
        if fallback == CreatorFallback::Forbidden {
            return None;
        }
    }
    search(&all_keys)
}

/// How close a file's map name is to the wanted one; lower is better, `None`
/// is too far to use.
pub(crate) fn name_score(candidate_base: &str, target_base: &str) -> Option<usize> {
    let cand = canonical_map_name(candidate_base);
    let target = canonical_map_name(target_base);
    if cand.is_empty() || target.is_empty() {
        return None;
    }
    if cand == target {
        return Some(0);
    }
    if cand.starts_with(&target) || target.starts_with(&cand) {
        return Some(1);
    }
    if cand.contains(&target) || target.contains(&cand) {
        let shorter = if cand.len() <= target.len() { &cand } else { &target };
        // "game" must not substring-match an unrelated longer name.
        if shorter.split(' ').filter(|t| !t.is_empty()).count() >= 2 || shorter.len() >= 8 {
            return Some(2);
        }
    }
    if tokens_in_order(&cand, &target) || tokens_in_order(&target, &cand) {
        return Some(2);
    }
    if shared_prefix_tokens(&cand, &target) >= 2 {
        return Some(4);
    }
    if !first_token_ok(&cand, &target) {
        return None;
    }
    let dist = levenshtein(&cand, &target);
    let max_len = cand.len().max(target.len());
    (dist <= 2.max(max_len / 4)).then_some(3 + dist)
}

fn first_token_ok(a: &str, b: &str) -> bool {
    let ta = a.split(' ').next().unwrap_or_default();
    let tb = b.split(' ').next().unwrap_or_default();
    if ta.is_empty() || tb.is_empty() {
        return false;
    }
    if ta == tb || ta.starts_with(tb) || tb.starts_with(ta) {
        return true;
    }
    ta.len().min(tb.len()) >= 6 && levenshtein(ta, tb) <= 2
}

/// `raccoon city east` is an ordered token subsequence of `raccoon city police station east wing`.
fn tokens_in_order(shorter: &str, longer: &str) -> bool {
    let a: Vec<&str> = shorter.split(' ').filter(|t| !t.is_empty()).collect();
    if a.len() < 2 {
        return false;
    }
    let mut i = 0;
    for token in longer.split(' ').filter(|t| !t.is_empty()) {
        if a.get(i) == Some(&token) {
            i += 1;
        }
        if i == a.len() {
            return true;
        }
    }
    false
}

fn shared_prefix_tokens(a: &str, b: &str) -> usize {
    a.split(' ')
        .filter(|t| !t.is_empty())
        .zip(b.split(' ').filter(|t| !t.is_empty()))
        .take_while(|(x, y)| x == y)
        .count()
}

fn pick_best_key<'a>(keys: &[&'a str], lookup: &'a PathLookup, target: &str) -> Option<&'a str> {
    let mut best: Option<(&str, usize, f64)> = None;
    for key in keys {
        let base = file_base_name(key);
        let Some(score) = name_score(&base, target) else {
            continue;
        };
        let clean = cleanliness(&base);
        let better = match best {
            None => true,
            Some((_, s, c)) => score < s || (score == s && clean < c),
        };
        if better {
            best = Some((key, score, clean));
        }
    }
    best.and_then(|(k, _, _)| lookup.get(k).map(String::as_str))
}

/// Some artists swap realm and map in the path, or ship a single file named
/// after the realm (`Gideon Meat Plant.gif` for The Game).
fn match_by_realm_swap_or_unique<'a>(
    keys: &[&'a str],
    lookup: &'a PathLookup,
    source_realm: &str,
    source_map: &str,
) -> Option<&'a str> {
    let src_realm = canonical_map_name(source_realm);
    let src_map = canonical_map_name(source_map);
    if src_map.is_empty() {
        return None;
    }
    let value = |k: &str| lookup.get(k).map(String::as_str);
    let canon_map = |k: &str| canonical_map_name(&file_base_name(k));

    let mut swapped = Vec::new();
    let mut same_realm = Vec::new();
    for &key in keys {
        let dest_realm = canonical_map_name(&dest_realm_name(key));
        let dest_map = canon_map(key);
        if !src_realm.is_empty() && dest_realm == src_realm {
            same_realm.push(key);
        }
        if dest_realm == src_map || (!src_realm.is_empty() && dest_map == src_realm && dest_realm != src_realm) {
            swapped.push(key);
        }
    }

    match swapped.len() {
        0 => {}
        1 => return value(swapped[0]),
        _ => {
            let named_for_realm: Vec<&str> = swapped.iter().copied().filter(|k| canon_map(k) == src_realm).collect();
            if !named_for_realm.is_empty() {
                return pick_best_key(&named_for_realm, lookup, source_realm);
            }
            if let Some(hit) = pick_best_key(&swapped, lookup, source_map) {
                return Some(hit);
            }
        }
    }

    // `Disturbed Ward/Disturbed Ward.png` when the source used the realm as the
    // map name (`Crotus Prenn Asylum.jpg`).
    let named_after_realm: Vec<&str> = same_realm
        .iter()
        .copied()
        .filter(|k| canon_map(k) == src_realm)
        .collect();
    if named_after_realm.len() == 1 {
        return value(named_after_realm[0]);
    }

    // A realm's only file, if it is named after the realm or the map; never a sibling map.
    if let [only] = same_realm[..] {
        let dest_map = canon_map(only);
        if dest_map == src_realm
            || dest_map == src_map
            || name_score(&file_base_name(only), source_map).is_some()
            || (!src_realm.is_empty() && name_score(&file_base_name(only), source_realm).is_some())
        {
            return value(only);
        }
    }
    if same_realm.len() > 1 {
        let first_canon = canon_map(same_realm[0]);
        if same_realm.iter().all(|k| canon_map(k) == first_canon) {
            return pick_best_key(&same_realm, lookup, source_map).or_else(|| {
                let mut sorted = same_realm.clone();
                sorted.sort_by(|a, b| cleanliness(&file_base_name(a)).total_cmp(&cleanliness(&file_base_name(b))));
                value(sorted[0])
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::logical_map_key_from_path;
    use CreatorFallback::{Allowed, Forbidden};

    fn lookup_of(keys: &[&str]) -> PathLookup {
        keys.iter().map(|k| ((*k).to_owned(), format!("/{k}"))).collect()
    }

    const BASE: &[&str] = &[
        "SamoelColt/The Macmillan Estate/Coal Tower.png",
        "EagerFace/The Macmillan Estate/Coal Tower.png",
        "SamoelColt/The Macmillan Estate/Shelter Woods.png",
        "Hens333/Autohaven Wreckers/Blood Lodge.png",
    ];
    const STANLEY: &[&str] = &[
        "StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg",
        "StanleyWav/Autohaven Wreckers/Blood Lodge - Istari.jpg",
    ];
    const MIXED: &[&str] = &[
        "DbDLeague/The MacMillan Estate/Coal Tower.png",
        "DbDLeague/The MacMillan Estate/Ironworks Of Misery.png",
        "DbDLeague/Autohaven Wreckers/Wreckers' Yard.png",
        "StanleyWav/Autohaven Wreckers/Wreckers Yard - Istari.jpg",
        "Hens333/Autohaven Wreckers/Azarov\u{2019}s Resting Place.webp",
        "SamoelColt/Autohaven Wreckers/Azarov's Resting Place.png",
        "KaiserAleex/Lery's Memorial Institute/Treatment Theatre.png",
        "SamoelColt/Léry's Memorial Institute/Treatment Theatre.png",
    ];
    const CATALOG: &[&str] = &[
        "StanleyWav/Backwater Swamp/Pale Rose - Istari.jpg",
        "StanleyWav/Grave of Glenvale/Dead Dawg Saloon EU - Istari.jpg",
        "StanleyWav/Hawkins National Laboratory/Underground Complex - Istari.jpg",
        "StanleyWav/The Decimated Borgo/Shattered Square - Istari.jpg",
        "StanleyWav/Gideon Meat Plant/Gideon Meat Plant.gif",
        "SamoelColt/Disturbed Ward/Crotus Prenn Asylum.jpg",
        "SamoelColt/Disturbed Ward/Father Cambell's Chapel.jpg",
        "SamoelColt/Gideon Meat Plant/The Game.jpg",
        "SamoelColt/Gideon Meat Plant/The Game (2).jpg",
        "SamoelColt/Ormond/Lake Mine.jpg",
        "SamoelColt/Raccoon City/Raccoon City Police Station (Lower Floor).jpg",
        "Hens333/Coldwind Farm/Rancid Abbatoir.webp",
        "KaiserAleex/Springwood/Badham Preeschool.png",
        "KaiserAleex/Red Forest/The Temple of Purgation.png",
        "EagerFace/Red Forest/Temple Of Purgation.jpg",
        "EagerFace/Hawkins National Laboratory/The Undrground Complex.jpg",
        "Hens333/Raccoon City/Raccoon City Police Station East Wing.webp",
        "Hens333/Raccoon City/Raccoon City Police Station West Wing.webp",
        "KaiserAleex/Raccoon City/Raccoon City East (Lower Floor).png",
    ];

    fn lookup() -> PathLookup {
        lookup_of(BASE)
    }
    fn stanley() -> PathLookup {
        lookup_of(&[BASE, STANLEY].concat())
    }
    fn mixed() -> PathLookup {
        lookup_of(&[BASE, STANLEY, MIXED].concat())
    }
    fn catalog() -> PathLookup {
        lookup_of(&[BASE, STANLEY, MIXED, CATALOG].concat())
    }

    fn find(key: &str, l: &PathLookup, creator: &str, fb: CreatorFallback) -> Option<String> {
        find_closest_map_match(key, l, creator, fb).map(str::to_owned)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn some(p: &str) -> Option<String> {
        Some(p.to_owned())
    }

    #[test]
    fn prefers_the_selected_creator_for_an_ocr_key() {
        assert_eq!(
            find("The Macmillan Estate/Coal Tower", &lookup(), "EagerFace", Allowed),
            some("/EagerFace/The Macmillan Estate/Coal Tower.png")
        );
    }

    #[test]
    fn falls_back_to_any_creator_when_preferred_has_no_copy() {
        assert_eq!(
            find("Autohaven Wreckers/Blood Lodge", &lookup(), "EagerFace", Allowed),
            some("/Hens333/Autohaven Wreckers/Blood Lodge.png")
        );
    }

    #[test]
    fn forbidden_fallback_never_leaves_the_chosen_creator() {
        assert_eq!(
            find("Autohaven Wreckers/Blood Lodge", &lookup(), "EagerFace", Forbidden),
            None
        );
    }

    #[test]
    fn switching_creator_for_the_same_logical_map_returns_that_creators_file() {
        let identity = logical_map_key_from_path("/SamoelColt/The Macmillan Estate/Coal Tower.png").unwrap();
        assert_eq!(
            find(&identity, &lookup(), "EagerFace", Forbidden),
            some("/EagerFace/The Macmillan Estate/Coal Tower.png")
        );
    }

    #[test]
    fn stanley_suffixed_filenames_still_match() {
        let l = stanley();
        assert_eq!(
            find("The Macmillan Estate/Coal Tower", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg")
        );
        assert_eq!(
            find("Autohaven Wreckers/Blood Lodge", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/Autohaven Wreckers/Blood Lodge - Istari.jpg")
        );
    }

    #[test]
    fn switching_away_from_a_stanley_file_finds_the_standard_filename() {
        let identity = logical_map_key_from_path("/StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg").unwrap();
        assert_eq!(
            find(&identity, &stanley(), "EagerFace", Forbidden),
            some("/EagerFace/The Macmillan Estate/Coal Tower.png")
        );
    }

    #[test]
    fn closest_name_ignores_apostrophes_accents_and_case() {
        let l = mixed();
        assert_eq!(
            find("Autohaven Wreckers/Wreckers' Yard", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/Autohaven Wreckers/Wreckers Yard - Istari.jpg")
        );
        assert_eq!(
            find("Autohaven Wreckers/Azarov's Resting Place", &l, "Hens333", Forbidden),
            some("/Hens333/Autohaven Wreckers/Azarov\u{2019}s Resting Place.webp")
        );
        assert_eq!(
            find("The Macmillan Estate/Ironworks of Misery", &l, "DbDLeague", Forbidden),
            some("/DbDLeague/The MacMillan Estate/Ironworks Of Misery.png")
        );
        assert_eq!(
            find(
                "Léry's Memorial Institute/Treatment Theatre",
                &l,
                "KaiserAleex",
                Forbidden
            ),
            some("/KaiserAleex/Lery's Memorial Institute/Treatment Theatre.png")
        );
    }

    #[test]
    fn closest_name_never_picks_a_different_map_of_the_same_realm() {
        assert_eq!(
            find("Autohaven Wreckers/Blood Lodge", &mixed(), "DbDLeague", Forbidden),
            None
        );
    }

    #[test]
    fn closest_name_drops_leading_the_regions_and_floors() {
        let l = catalog();
        assert_eq!(
            find("Backwater Swamp/The Pale Rose", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/Backwater Swamp/Pale Rose - Istari.jpg")
        );
        assert_eq!(
            find("Grave of Glenvale/Dead Dawg Saloon", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/Grave of Glenvale/Dead Dawg Saloon EU - Istari.jpg")
        );
        assert_eq!(
            find(
                "Hawkins National Laboratory/The Underground Complex",
                &l,
                "StanleyWav",
                Forbidden
            ),
            some("/StanleyWav/Hawkins National Laboratory/Underground Complex - Istari.jpg")
        );
        assert_eq!(
            find("The Decimated Borgo/The Shattered Square", &l, "StanleyWav", Forbidden),
            some("/StanleyWav/The Decimated Borgo/Shattered Square - Istari.jpg")
        );
    }

    #[test]
    fn closest_name_prefers_the_unsuffixed_file_over_a_floor_variant() {
        assert_eq!(
            find("Gideon Meat Plant/The Game", &catalog(), "SamoelColt", Forbidden),
            some("/SamoelColt/Gideon Meat Plant/The Game.jpg")
        );
    }

    #[test]
    fn closest_name_matches_typos_missing_words_and_swapped_realms() {
        let l = catalog();
        let cases = [
            (
                "Coldwind Farm/Rancid Abattoir",
                "Hens333",
                "/Hens333/Coldwind Farm/Rancid Abbatoir.webp",
            ),
            (
                "Crotus Prenn Asylum/Father Campbell's Chapel",
                "SamoelColt",
                "/SamoelColt/Disturbed Ward/Father Cambell's Chapel.jpg",
            ),
            (
                "Springwood/Badham Preschool",
                "KaiserAleex",
                "/KaiserAleex/Springwood/Badham Preeschool.png",
            ),
            (
                "Ormond/Ormond Lake Mine",
                "SamoelColt",
                "/SamoelColt/Ormond/Lake Mine.jpg",
            ),
            (
                "Red Forest/Temple of Purgation",
                "KaiserAleex",
                "/KaiserAleex/Red Forest/The Temple of Purgation.png",
            ),
            (
                "Hawkins National Laboratory/The Underground Complex",
                "EagerFace",
                "/EagerFace/Hawkins National Laboratory/The Undrground Complex.jpg",
            ),
        ];
        for (key, creator, expected) in cases {
            assert_eq!(find(key, &l, creator, Forbidden), some(expected), "{key} @ {creator}");
        }
    }

    #[test]
    fn finds_a_unique_realm_file_named_after_the_realm() {
        let l = catalog();
        let cases = [
            (
                "Gideon Meat Plant/The Game",
                "StanleyWav",
                "/StanleyWav/Gideon Meat Plant/Gideon Meat Plant.gif",
            ),
            (
                "Crotus Prenn Asylum/Disturbed Ward",
                "SamoelColt",
                "/SamoelColt/Disturbed Ward/Crotus Prenn Asylum.jpg",
            ),
            (
                "Raccoon City/Raccoon City Police Station East Wing",
                "SamoelColt",
                "/SamoelColt/Raccoon City/Raccoon City Police Station (Lower Floor).jpg",
            ),
            (
                "Raccoon City/Raccoon City East (Lower Floor)",
                "Hens333",
                "/Hens333/Raccoon City/Raccoon City Police Station East Wing.webp",
            ),
        ];
        for (key, creator, expected) in cases {
            assert_eq!(find(key, &l, creator, Forbidden), some(expected), "{key} @ {creator}");
        }
    }

    #[test]
    fn name_scores_match_upstream_reference_values() {
        let cases: &[(&str, &str, Option<usize>)] = &[
            ("Coal Tower 1 - Istari", "Coal Tower", Some(0)),
            ("Gideon Meat Plant", "The Game", None),
            ("Rancid Abbatoir", "Rancid Abattoir", Some(5)),
            ("Badham Preeschool", "Badham Preschool", Some(4)),
            ("Father Cambell's Chapel", "Father Campbell's Chapel", Some(4)),
            (
                "Raccoon City Police Station East Wing",
                "Raccoon City East (Lower Floor)",
                Some(2),
            ),
            (
                "Raccoon City Police Station (Lower Floor)",
                "Raccoon City Police Station East Wing",
                Some(1),
            ),
            ("Lake Mine", "Ormond Lake Mine", Some(2)),
            ("Midwich (Lower Floor)", "Midwich Elementary School", Some(1)),
            ("Game", "The Game Over", Some(1)),
            ("The Undrground Complex", "The Underground Complex", Some(4)),
            ("Dead Sands", "Dead Sand", Some(1)),
            ("Blood Lodge", "Wreckers Yard", None),
            ("Temple Of Purgation", "The Temple of Purgation", Some(0)),
            ("Tricksters Delusion", "Trickster's Delusion", Some(0)),
            ("Forgotten Ruins", "Forgotten Ruins (Lower Floor)", Some(0)),
        ];
        for (cand, target, expected) in cases {
            assert_eq!(name_score(cand, target), *expected, "{cand} vs {target}");
        }
    }

    #[test]
    fn degenerate_keys_return_nothing_or_the_first_key() {
        assert_eq!(find("", &lookup(), "", Allowed), None);
        assert_eq!(find("x", &PathLookup::new(), "", Allowed), None);
        // A key that folds to nothing is a substring of every key: first key wins, as upstream.
        assert_eq!(
            find("//", &lookup(), "", Allowed),
            some("/SamoelColt/The Macmillan Estate/Coal Tower.png")
        );
    }
}
