//! `Creator/Realm/Map` path parsing, shared by the catalogue, hotkeys and the matcher.

use serde::{Deserialize, Serialize};

/// Creator bucket of flat custom maps, which have no creator/realm folders.
pub const CUSTOM_BUCKET: &str = "Custom";

/// Logical parts of a map path. `map` keeps the extension, `base` drops it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapPath {
    pub creator: String,
    pub realm: String,
    pub map: String,
    pub base: String,
}

/// Removes the last `.ext` of the whole string (`/\.[^.]+$/`); slashes are not
/// special, exactly as upstream.
pub fn strip_extension(key: &str) -> &str {
    match key.rfind('.') {
        Some(dot) if dot + 1 < key.len() => &key[..dot],
        _ => key,
    }
}

fn segments(path: &str) -> Vec<String> {
    path.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// File name of a key without its extension.
pub fn file_base_name(key: &str) -> String {
    let normalised = key.replace('\\', "/");
    let last = normalised.rsplit('/').next().unwrap_or_default();
    strip_extension(last).to_owned()
}

/// Splits `/Creator/Realm/Map.png`, `Creator\Realm\Map.png` or a flat custom
/// `/My Map.png` (bucketed under [`CUSTOM_BUCKET`]). `None` for an empty path.
pub fn parse_map_path(path: &str) -> Option<MapPath> {
    let parts = segments(path);
    let map = parts.last()?.clone();
    let base = strip_extension(&map).to_owned();
    let (creator, realm) = if parts.len() >= 3 {
        (parts[0].clone(), parts[parts.len() - 2].clone())
    } else {
        (CUSTOM_BUCKET.to_owned(), CUSTOM_BUCKET.to_owned())
    };
    Some(MapPath {
        creator,
        realm,
        map,
        base,
    })
}

/// `Creator/Realm/Map.png` → `Realm/Map`, the creator-independent identity of a
/// map. `None` for flat custom files.
pub fn logical_map_key_from_path(path: &str) -> Option<String> {
    let parts = segments(path);
    if parts.len() < 3 {
        return None;
    }
    let map = strip_extension(&parts[parts.len() - 1]);
    let realm = &parts[parts.len() - 2];
    (!map.is_empty() && !realm.is_empty()).then(|| format!("{realm}/{map}"))
}

/// Realm and map of a detector key (`Realm/Map`) or a full path. The
/// extension is stripped from the whole string before splitting.
pub(crate) fn split_realm_map(map_key: &str) -> (String, String) {
    let normalised = map_key.replace('\\', "/");
    let parts: Vec<&str> = strip_extension(&normalised)
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match parts.len() {
        n if n >= 3 => (parts[n - 2].to_owned(), parts[n - 1].to_owned()),
        2 => (parts[0].to_owned(), parts[1].to_owned()),
        _ => (String::new(), parts.first().copied().unwrap_or_default().to_owned()),
    }
}

/// Realm folder of a `Creator/Realm/Map` key, empty for shorter keys.
pub(crate) fn dest_realm_name(key: &str) -> String {
    let parts = segments(key);
    if parts.len() >= 3 {
        parts[parts.len() - 2].clone()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp(creator: &str, realm: &str, map: &str, base: &str) -> MapPath {
        MapPath {
            creator: creator.into(),
            realm: realm.into(),
            map: map.into(),
            base: base.into(),
        }
    }

    #[test]
    fn strip_extension_matches_the_upstream_regex() {
        assert_eq!(strip_extension("Coal Tower.png"), "Coal Tower");
        assert_eq!(strip_extension("foo.bar/baz"), "foo");
        assert_eq!(strip_extension("a/b/.hidden"), "a/b/");
        assert_eq!(strip_extension("c."), "c.");
        assert_eq!(strip_extension("x.tar.gz"), "x.tar");
        assert_eq!(strip_extension("none"), "none");
    }

    #[test]
    fn logical_key_strips_creator_and_extension() {
        assert_eq!(
            logical_map_key_from_path("/SamoelColt/The Macmillan Estate/Coal Tower.png").as_deref(),
            Some("The Macmillan Estate/Coal Tower")
        );
        assert_eq!(
            logical_map_key_from_path("\\EagerFace\\The Macmillan Estate\\Coal Tower.png").as_deref(),
            Some("The Macmillan Estate/Coal Tower")
        );
    }

    #[test]
    fn logical_key_is_none_for_short_custom_paths() {
        assert_eq!(logical_map_key_from_path("/mymap.png"), None);
        assert_eq!(logical_map_key_from_path(""), None);
    }

    #[test]
    fn parse_splits_leading_slash_paths() {
        assert_eq!(
            parse_map_path("/SamoelColt/The Macmillan Estate/Coal Tower.png"),
            Some(mp("SamoelColt", "The Macmillan Estate", "Coal Tower.png", "Coal Tower"))
        );
    }

    #[test]
    fn parse_splits_backslash_paths_and_bare_keys() {
        let expected = Some(mp("EagerFace", "The Macmillan Estate", "Coal Tower.png", "Coal Tower"));
        assert_eq!(
            parse_map_path("\\EagerFace\\The Macmillan Estate\\Coal Tower.png"),
            expected
        );
        assert_eq!(
            parse_map_path("EagerFace/The Macmillan Estate/Coal Tower.png"),
            expected
        );
    }

    #[test]
    fn parse_buckets_flat_custom_files() {
        assert_eq!(
            parse_map_path("/My Custom Map.png"),
            Some(mp("Custom", "Custom", "My Custom Map.png", "My Custom Map"))
        );
    }

    #[test]
    fn parse_returns_none_for_empty_input() {
        assert_eq!(parse_map_path(""), None);
        assert_eq!(parse_map_path("//"), None);
    }

    #[test]
    fn split_realm_map_handles_every_arity() {
        assert_eq!(split_realm_map("c/r/m.png"), ("r".into(), "m".into()));
        assert_eq!(split_realm_map("r/m"), ("r".into(), "m".into()));
        assert_eq!(split_realm_map("m"), (String::new(), "m".into()));
        assert_eq!(split_realm_map("dr. x/y"), (String::new(), "dr".into()));
    }
}
