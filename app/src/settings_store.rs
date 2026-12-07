//! Persistent settings: typed values for the app, the raw JSON object kept
//! around so keys this version does not know survive a save, and the lobby
//! identity, which never leaves the backend.
//!
//! Writes are debounced (sliders fire every few tens of milliseconds) and
//! atomic; a corrupt file is moved aside to `.bak` and defaults are used.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use dbd_core::settings::{SettingChange, SettingError, Settings};
pub use dbd_services::lobby::Identity;
use serde_json::{Map, Value};
use tokio::sync::{Notify, watch};

const WRITE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Debug)]
struct Inner {
    raw: Map<String, Value>,
    dirty: bool,
}

#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    inner: Mutex<Inner>,
    tx: watch::Sender<Settings>,
    write: Notify,
}

impl SettingsStore {
    /// Loads `path`, creating defaults when it is missing or unreadable.
    pub fn load(path: PathBuf) -> Self {
        let raw = read_object(&path);
        let settings = Settings::from_json(&raw);
        let mut raw = settings.to_json(&raw);
        let mut dirty = !path.exists();
        if !raw.get("id").is_some_and(|v| v.is_string() || v.is_number()) {
            raw.insert("id".into(), Value::String(uuid::Uuid::new_v4().to_string()));
            dirty = true;
        }
        let (tx, _) = watch::channel(settings);
        Self {
            path,
            inner: Mutex::new(Inner { raw, dirty }),
            tx,
            write: Notify::new(),
        }
    }

    pub fn get(&self) -> Settings {
        self.tx.borrow().clone()
    }

    /// Every settings change, as full snapshots.
    pub fn subscribe(&self) -> watch::Receiver<Settings> {
        self.tx.subscribe()
    }

    /// A change requested by the UI, validated.
    pub fn apply(&self, change: SettingChange) -> Result<Settings, SettingError> {
        self.modify(|s| s.apply(change))
    }

    /// A change made by the backend itself (dragged position, hotkeys,
    /// detection switch).
    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Settings {
        let result: Result<Settings, std::convert::Infallible> = self.modify(|s| {
            f(s);
            Ok(())
        });
        result.unwrap_or_else(|never| match never {})
    }

    /// Read-modify-write under the store lock, so concurrent changes (two
    /// commands, a command and a window drag) never overwrite each other.
    fn modify<E>(&self, f: impl FnOnce(&mut Settings) -> Result<(), E>) -> Result<Settings, E> {
        let mut inner = lock(&self.inner);
        let current = self.tx.borrow().clone();
        let mut next = current.clone();
        f(&mut next)?;
        if next != current {
            inner.raw = next.to_json(&inner.raw);
            inner.dirty = true;
            self.tx.send_replace(next.clone());
            drop(inner);
            self.write.notify_one();
        }
        Ok(next)
    }

    pub fn identity(&self) -> Identity {
        let inner = lock(&self.inner);
        Identity {
            token: inner
                .raw
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            id: inner.raw.get("id").and_then(|v| match v {
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            }),
        }
    }

    pub fn set_identity(&self, identity: &Identity) {
        {
            let mut inner = lock(&self.inner);
            inner.raw.insert("token".into(), Value::String(identity.token.clone()));
            if let Some(id) = &identity.id {
                inner.raw.insert("id".into(), Value::String(id.clone()));
            }
            inner.dirty = true;
        }
        self.write.notify_one();
    }

    /// Writes pending changes after [`WRITE_DEBOUNCE`] of quiet. Runs until the
    /// app exits; [`Self::flush`] covers the last change.
    pub async fn run_writer(&self) {
        loop {
            self.write.notified().await;
            loop {
                tokio::select! {
                    () = self.write.notified() => {}
                    () = tokio::time::sleep(WRITE_DEBOUNCE) => break,
                }
            }
            if let Some(bytes) = self.take_dirty()
                && let Err(e) = dbd_services::fs::write_atomic(&self.path, &bytes).await
            {
                tracing::error!(error = %e, "settings: cannot save");
                lock(&self.inner).dirty = true;
            }
        }
    }

    /// Writes synchronously if anything is pending (exit path).
    pub fn flush(&self) {
        if let Some(bytes) = self.take_dirty()
            && let Err(e) = dbd_services::fs::write_atomic_blocking(&self.path, &bytes)
        {
            tracing::error!(error = %e, "settings: cannot save on exit");
        }
    }

    /// Settings as written in the debug log: an allow-list, never the identity.
    pub fn reportable(&self) -> Value {
        let s = self.get();
        serde_json::json!({
            "mapDetection": s.map_detection,
            "ocrLanguage": s.ocr_language,
            "detectionMode": s.detection_mode,
            "endgameDetection": s.endgame_detection,
            "detectInCustoms": s.detect_in_customs,
            "preferredCreator": s.preferred_creator,
        })
    }

    fn take_dirty(&self) -> Option<Vec<u8>> {
        let mut inner = lock(&self.inner);
        if !inner.dirty {
            return None;
        }
        inner.dirty = false;
        serde_json::to_vec(&inner.raw).ok()
    }
}

fn read_object(path: &Path) -> Map<String, Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Map::new(),
        Err(e) => {
            tracing::error!(error = %e, "settings: cannot read the settings file");
            return Map::new();
        }
    };
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        map
    } else {
        tracing::error!("settings: corrupt settings file, keeping a .bak and starting from defaults");
        if let Err(e) = std::fs::copy(path, dbd_services::fs::with_suffix(path, ".bak")) {
            tracing::warn!(error = %e, "settings: cannot back up the corrupt file");
        }
        Map::new()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults_and_an_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(dir.path().join("settings-app.json"));
        assert_eq!(store.get(), Settings::default());
        assert!(store.identity().id.is_some());
        assert_eq!(store.identity().token, "");
    }

    #[test]
    fn corrupt_files_are_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings-app.json");
        std::fs::write(&path, "[1, 2").unwrap();
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get(), Settings::default());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings-app.json.bak")).unwrap(),
            "[1, 2"
        );
    }

    #[test]
    fn flush_keeps_unknown_and_private_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings-app.json");
        std::fs::write(&path, r#"{"token":"t","id":42,"legacy":true,"size":"300"}"#).unwrap();
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.identity().id.as_deref(), Some("42"));
        store.apply(SettingChange::Opacity(0.7)).unwrap();
        store.flush();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["token"], "t");
        assert_eq!(saved["legacy"], true);
        assert_eq!(saved["size"], 300);
        assert_eq!(saved["opacity"], 0.7);
        assert!(store.reportable().get("token").is_none());
    }

    #[test]
    fn invalid_changes_are_refused_without_side_effects() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(dir.path().join("s.json"));
        let mut rx = store.subscribe();
        rx.mark_unchanged();
        assert!(store.apply(SettingChange::Size(5)).is_err());
        assert!(!rx.has_changed().unwrap());
        store.update(|s| s.overlay_x = Some(10));
        assert!(rx.has_changed().unwrap());
    }

    #[test]
    fn identity_debug_hides_the_token() {
        let id = Identity {
            token: "secret".into(),
            id: None,
        };
        assert!(!format!("{id:?}").contains("secret"));
    }
}
