//! Which names are realms. A realm only gives context to the OCR matcher; a
//! map name wrongly treated as a realm becomes undetectable.

use std::collections::HashSet;

use crate::names::fold_name;

/// The maintained list of realms. Add new DLC realms here: a creator folder
/// only counts as a realm when its name is not also a map name, and map names
/// are "every game name not listed here".
pub const FALLBACK_REALMS: &[&str] = &[
    "autohaven wreckers",
    "backwater swamp",
    "coldwind farm",
    "crotus prenn asylum",
    "dvarka deepwood",
    "forsaken boneyard",
    "gideon meat plant",
    "grave of glenvale",
    "haddonfield",
    "hawkins national laboratory",
    "léry's memorial institute",
    "lery's memorial institute",
    "ormond",
    "raccoon city",
    "red forest",
    "silent hill",
    "sleepless district",
    "springwood",
    "the decimated borgo",
    "the macmillan estate",
    "withered isle",
    "yamaoka estate",
];

/// Folds of every game name that is a map (not a known realm).
pub fn compute_map_name_folds<'a>(
    english_keys: impl IntoIterator<Item = &'a str>,
    realm_keys: impl IntoIterator<Item = &'a str>,
) -> HashSet<String> {
    let realm_folds: HashSet<String> = realm_keys.into_iter().map(fold_name).collect();
    english_keys
        .into_iter()
        .map(fold_name)
        .filter(|f| !realm_folds.contains(f))
        .collect()
}

/// True when a creator folder is a genuine realm, i.e. not named after a map.
/// `KaiserAleex` and `SamoelColt` store Crotus Prenn Asylum under `Disturbed Ward`,
/// which is a map: letting it in would hide that map from detection.
pub fn is_real_realm_folder<S: std::hash::BuildHasher>(folder_name: &str, map_name_folds: &HashSet<String, S>) -> bool {
    !map_name_folds.contains(&fold_name(folder_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_names::GameNames;

    fn map_folds() -> HashSet<String> {
        let names = GameNames::bundled();
        let english: Vec<&str> = names.english_keys().collect();
        compute_map_name_folds(english, FALLBACK_REALMS.iter().copied())
    }

    #[test]
    fn map_name_set_contains_disturbed_ward_but_no_genuine_realm() {
        let folds = map_folds();
        assert!(folds.contains(&fold_name("Disturbed Ward")));
        for realm in [
            "The MacMillan Estate",
            "Crotus Prenn Asylum",
            "Sleepless District",
            "Gideon Meat Plant",
        ] {
            assert!(!folds.contains(&fold_name(realm)), "{realm} is a realm");
        }
    }

    #[test]
    fn folders_named_after_maps_are_not_realms() {
        let folds = map_folds();
        assert!(!is_real_realm_folder("Disturbed Ward", &folds));
        assert!(!is_real_realm_folder("disturbed ward", &folds));
        assert!(is_real_realm_folder("Crotus Prenn Asylum", &folds));
        assert!(is_real_realm_folder("Sleepless District", &folds));
        assert!(is_real_realm_folder("Haddonfield", &folds));
    }
}
