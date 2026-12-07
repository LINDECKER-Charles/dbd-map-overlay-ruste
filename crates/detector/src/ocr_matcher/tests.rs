//! Port of upstream `test/map-detector/ocr-matcher.test.js`, plus the matcher
//! half of `ocr-pipeline.test.js` with the OCR replaced by the lines it reads.

use dbd_core::game_names::GameNames;
use dbd_core::realms::FALLBACK_REALMS;

use super::*;
use crate::realm_keys::map_name_folds;
use crate::test_support::upstream_dir;

fn table(entries: &[(&str, &str)]) -> IndexMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn build_matcher() -> OcrMatcher {
    let names = [
        ("blood lodge", "Blood Lodge"),
        ("autohaven wreckers", "Autohaven Wreckers"),
        ("the macmillan estate", "The MacMillan Estate"),
        ("coal tower", "Coal Tower"),
    ];
    OcrMatcher::new(
        table(&names),
        table(&names),
        RealmKeys::new(["autohaven wreckers", "the macmillan estate"]),
    )
}

/// Upstream `buildProductionMatcher`: `en.json` only, folded English keys only.
fn english_tables() -> (IndexMap<String, String>, IndexMap<String, String>) {
    let names = GameNames::bundled();
    let en = names.languages().iter().find(|t| t.code == "en").unwrap();
    let mut reverse = IndexMap::new();
    let mut normalized = IndexMap::new();
    for (english, localized) in &en.names {
        reverse.insert(lower_trim(localized), english.clone());
        reverse.insert(lower_trim(english), english.clone());
        let norm = fold_name(english);
        if js_len(&norm) > 2 {
            normalized.entry(norm).or_insert_with(|| english.clone());
        }
    }
    (reverse, normalized)
}

fn production_matcher() -> OcrMatcher {
    let (reverse, normalized) = english_tables();
    OcrMatcher::new(reverse, normalized, RealmKeys::fallback())
}

/// Upstream `buildAugmentedMatcher`: realms grown from the creator folders of
/// the upstream `maps/` tree, through the production folder scan.
fn augmented_matcher(creators: &[&str]) -> Option<OcrMatcher> {
    let maps = upstream_dir().join("maps");
    if !maps.is_dir() {
        eprintln!(
            "skipped: upstream maps dir {} not found (set DBD_UPSTREAM_DIR)",
            maps.display()
        );
        return None;
    }
    // Only the listed creators, as upstream: copy their realm folder names.
    let photo = tempfile::tempdir().unwrap();
    for creator in creators {
        for realm in std::fs::read_dir(maps.join(creator)).unwrap() {
            let realm = realm.unwrap();
            if realm.file_type().unwrap().is_dir() {
                std::fs::create_dir_all(photo.path().join(creator).join(realm.file_name())).unwrap();
            }
        }
    }
    let names = GameNames::bundled();
    let en = names.languages().iter().find(|t| t.code == "en").unwrap();
    let realms = RealmKeys::fallback();
    realms.reload(Some(photo.path()), &map_name_folds(en.names.keys().map(String::as_str)));
    let (reverse, normalized) = english_tables();
    Some(OcrMatcher::new(reverse, normalized, realms))
}

#[test]
fn map_line_first_realm_line_second_resolves_to_the_map_and_captures_the_realm() {
    assert_eq!(
        build_matcher().match_lines(&["Blood Lodge", "Autohaven Wreckers"]),
        Some(MapMatch::new(Some("Autohaven Wreckers"), "Blood Lodge"))
    );
}

#[test]
fn realm_line_first_map_line_second_still_resolves_to_the_map() {
    assert_eq!(
        build_matcher().match_lines(&["Autohaven Wreckers", "Blood Lodge"]),
        Some(MapMatch::new(Some("Autohaven Wreckers"), "Blood Lodge"))
    );
}

#[test]
fn only_the_realm_line_is_readable_returns_none_never_the_realm_as_map() {
    assert_eq!(
        build_matcher().match_lines(&["Autohaven Wreckers", "garbled unreadable ocr junk"]),
        None
    );
}

#[test]
fn no_lines_match_anything_returns_none() {
    assert_eq!(
        build_matcher().match_lines(&["totally unrelated text", "more noise"]),
        None
    );
}

#[test]
fn map_name_split_across_two_lines_is_reconstructed_in_pass_2() {
    assert_eq!(
        build_matcher().match_lines(&["Coal", "Tower"]),
        Some(MapMatch::new(None, "Coal Tower"))
    );
}

#[test]
fn disturbed_ward_resolves_as_the_map_and_crotus_prenn_asylum_as_its_realm() {
    let matcher = production_matcher();
    assert_eq!(
        matcher.match_lines(&["CROTUS PRENN ASYLUM", "DISTURBED WARD"]),
        Some(MapMatch::new(Some("Crotus Prenn Asylum"), "Disturbed Ward"))
    );
    assert_eq!(
        matcher.match_lines(&["DISTURBED WARD"]),
        Some(MapMatch::new(None, "Disturbed Ward"))
    );
}

#[test]
fn folder_augmented_realms_never_misclassify_disturbed_ward_as_a_realm() {
    let Some(matcher) = augmented_matcher(&["Hens333", "KaiserAleex"]) else {
        return;
    };
    assert_eq!(
        matcher.match_lines(&["CROTUS PRENN ASYLUM", "DISTURBED WARD"]),
        Some(MapMatch::new(Some("Crotus Prenn Asylum"), "Disturbed Ward"))
    );
    assert_eq!(
        matcher.match_lines(&["DISTURBED WARD"]),
        Some(MapMatch::new(None, "Disturbed Ward"))
    );
}

#[test]
fn sleepless_district_is_a_realm_not_a_map_in_a_folder_augmented_install() {
    let Some(matcher) = augmented_matcher(&["KaiserAleex", "SamoelColt", "Hens333"]) else {
        return;
    };
    assert_eq!(
        matcher.match_lines(&["SLEEPLESS DISTRICT", "TRICKSTER'S DELUSION"]),
        Some(MapMatch::new(Some("Sleepless District"), "Trickster's Delusion"))
    );
}

#[test]
fn map_named_creator_folder_does_not_hide_the_map_without_the_upstream_tree() {
    let photo = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(photo.path().join("KaiserAleex/Disturbed Ward")).unwrap();
    let names = GameNames::bundled();
    let index = NameIndex::build(&names);
    let realms = RealmKeys::fallback();
    realms.reload(
        Some(photo.path()),
        &map_name_folds(index.english_keys.iter().map(String::as_str)),
    );
    let matcher = OcrMatcher::from_index(&index, realms);
    assert_eq!(
        matcher.match_lines(&["CROTUS PRENN ASYLUM", "DISTURBED WARD"]),
        Some(MapMatch::new(Some("Crotus Prenn Asylum"), "Disturbed Ward"))
    );
}

/// `ocr-pipeline.test.js` matcher: `reverse` and `normalized` both hold the
/// lowercase key, unfolded.
fn pipeline_matcher(entries: &[(&str, &str)], realms: &[&str]) -> OcrMatcher {
    let lowered: Vec<(String, String)> = entries
        .iter()
        .map(|(k, v)| (k.to_lowercase(), (*v).to_owned()))
        .collect();
    let map: IndexMap<String, String> = lowered.into_iter().collect();
    OcrMatcher::new(map.clone(), map, RealmKeys::new(realms.iter().copied()))
}

fn ocr(lines: &[&str]) -> Vec<OcrLine> {
    lines
        .iter()
        .map(|t| OcrLine {
            text: (*t).to_owned(),
            confidence: 0.99,
        })
        .collect()
}

#[test]
fn pipeline_reads_the_map_name_over_a_dense_foliage_background() {
    let matcher = pipeline_matcher(
        &[("freddy fazbear's pizza", "Freddy Fazbear's Pizza")],
        &["withered isle"],
    );
    let result = matcher
        .match_ocr_lines(&ocr(&["Freddy Fazbear's Pizza", "Withered Isle"]))
        .unwrap();
    assert_eq!(result.map, "Freddy Fazbear's Pizza");
    // Realms come back as the lowercase realm key unless a table translates them.
    assert_eq!(result.realm.as_deref(), Some("withered isle"));
}

#[test]
fn pipeline_reads_the_map_name_over_a_misty_swamp_background() {
    let matcher = pipeline_matcher(&[("forgotten ruins", "Forgotten Ruins")], &["the decimated borgo"]);
    let result = matcher
        .match_ocr_lines(&ocr(&["FORGOTTEN RUINS", "THE DECIMATED BORGO"]))
        .unwrap();
    assert_eq!(result.map, "Forgotten Ruins");
    assert_eq!(result.realm.as_deref(), Some("the decimated borgo"));
}

#[test]
fn pipeline_loading_tip_lines_do_not_match_through_the_fuzzy_fallbacks() {
    let matcher = pipeline_matcher(
        &[
            ("forgotten ruins", "Forgotten Ruins"),
            ("freddy fazbear's pizza", "Freddy Fazbear's Pizza"),
        ],
        &["withered isle"],
    );
    let tip = ocr(&[
        "TIP",
        "Survivors can hide in lockers to avoid detection.",
        "Repairing generators powers the exit gates.",
        "LOADING",
    ]);
    assert_eq!(matcher.match_ocr_lines(&tip), None);
}

#[test]
fn short_ocr_lines_are_dropped_before_matching() {
    let matcher = build_matcher();
    assert_eq!(
        title_lines(&ocr(&["  Coal  ", " Tow", "Tower", "\u{feff}abc "])),
        vec!["Coal", "Tower"]
    );
    assert_eq!(matcher.match_ocr_lines(&ocr(&["abc", "de"])), None);
    assert_eq!(matcher.match_ocr_lines(&[]), None);
    assert_eq!(build_matcher().match_lines::<&str>(&[]), None);
}

#[test]
fn every_strategy_resolves_against_the_production_tables() {
    let index = NameIndex::build(&GameNames::bundled());
    let matcher = OcrMatcher::from_index(&index, RealmKeys::fallback());
    let map = |lines: &[&str]| matcher.match_lines(lines).map(|m| m.detection_key());

    // Exact localised names, including scripts that fold to nothing.
    assert_eq!(
        map(&["ENTREPÔT DE CHARBON", "LA PROPRIÉTÉ MACMILLAN"]).as_deref(),
        Some("The MacMillan Estate/Coal Tower")
    );
    assert_eq!(
        map(&["マクミラン・エステート", "コール・タワー"]).as_deref(),
        Some("The MacMillan Estate/Coal Tower")
    );
    assert_eq!(map(&["Угольная Башня"]).as_deref(), Some("Coal Tower"));
    // Folded: OCR dropped the apostrophe and the accent.
    assert_eq!(
        map(&["LERYS MEMORIAL INSTITUTE", "TREATMENT THEATRE"]).as_deref(),
        Some("Léry's Memorial Institute/Treatment Theatre")
    );
    // Substring of a folded name.
    assert_eq!(
        map(&["POLICE STATION EAST"]).as_deref(),
        Some("Raccoon City Police Station East Wing")
    );
    // Fuzzy name: two OCR misreads.
    assert_eq!(map(&["GR0ANING ST0REHOUSE"]).as_deref(), Some("Groaning Storehouse"));
    // Fuzzy realm with an OCR misread, map exact.
    assert_eq!(
        map(&["COLDWlND FARM", "ROTTEN FIELDS"]).as_deref(),
        Some("Coldwind Farm/Rotten Fields")
    );
}

#[test]
fn realms_reloaded_later_reach_a_matcher_already_in_use() {
    let realms = RealmKeys::new(Vec::<String>::new());
    let matcher = OcrMatcher::new(
        table(&[
            ("blood lodge", "Blood Lodge"),
            ("autohaven wreckers", "Autohaven Wreckers"),
        ]),
        table(&[]),
        realms.clone(),
    );
    assert_eq!(
        matcher.match_lines(&["Autohaven Wreckers", "Blood Lodge"]),
        Some(MapMatch::new(None, "Autohaven Wreckers"))
    );
    realms.reload(None, &map_name_folds(std::iter::empty()));
    assert!(FALLBACK_REALMS.contains(&"autohaven wreckers"));
    assert_eq!(
        matcher.match_lines(&["Autohaven Wreckers", "Blood Lodge"]),
        Some(MapMatch::new(Some("Autohaven Wreckers"), "Blood Lodge"))
    );
}
