//! The set of realm names, shared live with the OCR matcher (upstream `_loadRealmKeys`).

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use dbd_core::realms::{FALLBACK_REALMS, compute_map_name_folds, is_real_realm_folder};
use indexmap::IndexSet;

/// Lowercase realm names. Cloning shares the set: a reload after a photo sync
/// reaches the matcher in use without rebuilding it. Only ever grows.
#[derive(Debug, Clone, Default)]
pub struct RealmKeys(Arc<RwLock<IndexSet<String>>>);

impl RealmKeys {
    /// A set holding exactly `keys` (expected lowercase), in order.
    pub fn new<I, S>(keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self(Arc::new(RwLock::new(keys.into_iter().map(Into::into).collect())))
    }

    /// [`FALLBACK_REALMS`] only.
    pub fn fallback() -> Self {
        Self::new(FALLBACK_REALMS.iter().copied())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.read().contains(key)
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// Adds [`FALLBACK_REALMS`], then every `<photo_dir>/<creator>/<realm>/`
    /// folder that is not named after a map (`map_name_folds`, see
    /// [`map_name_folds`]). Returns how many folders were accepted. A missing
    /// photo dir or a scan error keeps what was added so far.
    pub fn reload<S: std::hash::BuildHasher>(
        &self,
        photo_dir: Option<&Path>,
        map_name_folds: &HashSet<String, S>,
    ) -> usize {
        let mut keys = self.0.write().unwrap_or_else(PoisonError::into_inner);
        keys.extend(FALLBACK_REALMS.iter().map(|r| (*r).to_owned()));
        let Some(photo_dir) = photo_dir.filter(|d| d.is_dir()) else {
            tracing::info!("photo dir not found, using fallback realms only");
            return 0;
        };
        let mut added = 0;
        let scan = (|| -> std::io::Result<()> {
            for creator in sorted_subdirs(photo_dir)? {
                for realm in sorted_subdirs(&photo_dir.join(&creator))? {
                    if is_real_realm_folder(&realm, map_name_folds) {
                        keys.insert(realm.to_lowercase());
                        added += 1;
                    } else {
                        tracing::info!("ignoring realm folder {realm:?} (name is a map, not a realm)");
                    }
                }
            }
            Ok(())
        })();
        match scan {
            Ok(()) => tracing::info!(
                "found {added} realm folder(s) in the photo dir, {} realm(s) in total",
                keys.len()
            ),
            Err(e) => tracing::warn!("photo dir scan failed ({e}), keeping {} realm(s)", keys.len()),
        }
        added
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, IndexSet<String>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Folds of every game name that is a map, from the English keys of the game tables.
pub fn map_name_folds<'a>(english_keys: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    compute_map_name_folds(english_keys, FALLBACK_REALMS.iter().copied())
}

/// Sub-directory names, sorted (upstream relied on Windows `readdir` order).
fn sorted_subdirs(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // `metadata` follows links, like upstream `statSync`.
        if std::fs::metadata(entry.path())?.is_dir()
            && let Ok(name) = entry.file_name().into_string()
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use dbd_core::game_names::GameNames;

    use super::*;

    fn folds() -> HashSet<String> {
        let names = GameNames::bundled();
        map_name_folds(names.english_keys())
    }

    #[test]
    fn reload_adds_real_realm_folders_and_skips_map_named_ones() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "KaiserAleex/Disturbed Ward",
            "KaiserAleex/Some New Realm",
            "Hens333/Crotus Prenn Asylum",
        ] {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        std::fs::write(dir.path().join("KaiserAleex/readme.txt"), "x").unwrap();
        std::fs::write(dir.path().join("loose.png"), "x").unwrap();

        let keys = RealmKeys::new(Vec::<String>::new());
        assert_eq!(keys.reload(Some(dir.path()), &folds()), 2);
        assert!(keys.contains("some new realm"));
        assert!(keys.contains("crotus prenn asylum"));
        assert!(!keys.contains("disturbed ward"));
        assert_eq!(keys.len(), FALLBACK_REALMS.len() + 1);
    }

    #[test]
    fn reload_is_cumulative_and_shared_by_clones() {
        let keys = RealmKeys::new(["custom"]);
        let shared = keys.clone();
        assert_eq!(keys.reload(None, &folds()), 0);
        assert!(shared.contains("custom"));
        assert!(shared.contains("withered isle"));

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Creator/Brand New Realm")).unwrap();
        keys.reload(Some(dir.path()), &folds());
        assert!(shared.contains("brand new realm"));
        assert!(shared.contains("custom"));
    }
}
