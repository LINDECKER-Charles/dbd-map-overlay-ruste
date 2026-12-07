//! Global hotkeys: the system actions (settings) and the per-map hotkeys
//! (`hotkeys.json`, upstream format). Accelerators are stored in the Electron
//! syntax and translated for `global-hotkey` at registration.
//!
//! Registration round-trips through the main thread: never call
//! [`Hotkeys::apply`] from a main-thread callback. The pressed-key handler
//! runs on the main thread and takes the `inner` lock, so no lock it needs is
//! ever held across a registration.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use dbd_core::Settings;
use dbd_core::hotkeys::{
    HotkeyConflict, MapHotkey, MapHotkeys, SystemAction, accelerator_to_display, canonical_accelerator,
    check_map_hotkey, check_system_hotkey,
};
use dbd_core::ipc::{CommandError, HotkeyIssue, HotkeysView, MapHotkeyView, SystemHotkeyView};
use dbd_core::settings::DetectionMode;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
use tokio::sync::watch;

/// What a registered shortcut does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    System(SystemAction),
    Map { map_key: String },
}

#[derive(Debug, Default)]
struct Inner {
    maps: MapHotkeys,
    bindings: HashMap<u32, Binding>,
    /// Shortcuts this module registered, unregistered by the next apply.
    registered: Vec<Shortcut>,
    suspended: bool,
}

#[derive(Debug)]
pub struct Hotkeys {
    file: PathBuf,
    inner: Mutex<Inner>,
    /// Serialises [`Hotkeys::apply`]; never taken by the key handler.
    applying: Mutex<()>,
    tx: watch::Sender<HotkeysView>,
}

impl Hotkeys {
    pub fn load(file: PathBuf) -> Self {
        let maps = read_maps(&file);
        Self {
            file,
            inner: Mutex::new(Inner {
                maps,
                ..Inner::default()
            }),
            applying: Mutex::new(()),
            tx: watch::channel(HotkeysView::default()).0,
        }
    }

    pub fn snapshot(&self) -> HotkeysView {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<HotkeysView> {
        self.tx.subscribe()
    }

    /// Action of a pressed shortcut.
    pub fn binding(&self, shortcut: &Shortcut) -> Option<Binding> {
        lock(&self.inner).bindings.get(&shortcut.id()).cloned()
    }

    pub fn set_suspended(&self, on: bool) {
        lock(&self.inner).suspended = on;
    }

    /// Re-registers everything from `settings` and the map hotkeys. Returns
    /// the accelerators that newly failed, for a notice.
    pub fn apply(&self, app: &AppHandle, settings: &Settings) -> Vec<String> {
        let _serial = lock(&self.applying);
        let gs = app.global_shortcut();
        let (previous, maps, suspended) = {
            let mut inner = lock(&self.inner);
            (
                std::mem::take(&mut inner.registered),
                inner.maps.clone(),
                inner.suspended,
            )
        };
        // Not `unregister_all`: it holds the plugin's handler lock across the
        // main-thread round trip, which deadlocks against a key press.
        if !previous.is_empty()
            && let Err(e) = gs.unregister_multiple(previous)
        {
            tracing::warn!(error = %e, "hotkeys: cannot unregister");
        }

        let mut bindings = HashMap::new();
        let mut registered = Vec::new();
        let mut try_register = |accelerator: &str, binding: Binding| -> Option<HotkeyIssue> {
            let Some(shortcut) = to_shortcut(accelerator) else {
                return Some(HotkeyIssue::Invalid);
            };
            if suspended {
                return None;
            }
            if bindings.contains_key(&shortcut.id()) {
                return Some(HotkeyIssue::Unavailable);
            }
            match gs.register(shortcut) {
                Ok(()) => {
                    bindings.insert(shortcut.id(), binding);
                    registered.push(shortcut);
                    None
                }
                Err(e) => {
                    tracing::warn!(accelerator, error = %e, "hotkeys: cannot register");
                    Some(HotkeyIssue::Unavailable)
                }
            }
        };

        let mut active: HashMap<String, SystemAction> = HashMap::new();
        let system: Vec<SystemHotkeyView> = SystemAction::ALL
            .into_iter()
            .map(|action| {
                let accelerator = settings.accelerator(action).to_owned();
                let issue = if action == SystemAction::DetectMap && settings.detection_mode != DetectionMode::Keybind {
                    Some(HotkeyIssue::Inactive)
                } else {
                    active.insert(canonical_accelerator(&accelerator), action);
                    try_register(&accelerator, Binding::System(action))
                };
                SystemHotkeyView {
                    action,
                    default_accelerator: action.default_accelerator().to_owned(),
                    accelerator,
                    issue,
                }
            })
            .collect();
        let maps: Vec<MapHotkeyView> = maps
            .iter()
            .map(|(accelerator, hotkey)| {
                let issue = match active.get(&canonical_accelerator(accelerator)) {
                    Some(action) => Some(HotkeyIssue::Shadowed { action: *action }),
                    None => try_register(
                        accelerator,
                        Binding::Map {
                            map_key: hotkey.map_key.clone(),
                        },
                    ),
                };
                MapHotkeyView {
                    id: hotkey.id.clone(),
                    accelerator: accelerator.clone(),
                    map_key: hotkey.map_key.clone(),
                    issue,
                }
            })
            .collect();
        {
            let mut inner = lock(&self.inner);
            inner.bindings = bindings;
            inner.registered = registered;
        }

        let view = HotkeysView {
            system,
            maps,
            suspended,
        };
        let failed = newly_failed(&self.tx.borrow(), &view);
        self.tx.send_replace(view);
        failed
    }

    /// Adds or replaces the hotkey of `accelerator`.
    pub fn save_map(&self, settings: &Settings, accelerator: &str, map_key: &str) -> Result<(), CommandError> {
        let accelerator = accelerator.split('+').map(str::trim).collect::<Vec<_>>().join("+");
        let map_key = map_key.trim();
        if map_key.is_empty() || map_key.len() > 500 {
            return Err(CommandError::invalid("mapKey"));
        }
        validate(&accelerator)?;
        check_map_hotkey(settings, &accelerator).map_err(conflict)?;
        let mut inner = lock(&self.inner);
        let id = inner
            .maps
            .get(&accelerator)
            .map_or_else(|| uuid::Uuid::new_v4().to_string(), |h| h.id.clone());
        inner.maps.insert(
            accelerator,
            MapHotkey {
                id,
                map_key: map_key.to_owned(),
            },
        );
        self.write(&inner.maps)
    }

    pub fn delete_map(&self, id: &str) -> Result<(), CommandError> {
        let mut inner = lock(&self.inner);
        let key = inner
            .maps
            .iter()
            .find(|(_, h)| h.id == id)
            .map(|(k, _)| k.clone())
            .ok_or(CommandError::NotFound)?;
        inner.maps.shift_remove(&key);
        self.write(&inner.maps)
    }

    /// Validates a system accelerator against the others and the map hotkeys.
    pub fn check_system(
        &self,
        settings: &Settings,
        action: SystemAction,
        accelerator: &str,
    ) -> Result<(), CommandError> {
        validate(accelerator)?;
        check_system_hotkey(settings, &lock(&self.inner).maps, action, accelerator).map_err(conflict)
    }

    fn write(&self, maps: &MapHotkeys) -> Result<(), CommandError> {
        let bytes = serde_json::to_vec_pretty(maps).map_err(CommandError::internal)?;
        dbd_services::fs::write_atomic_blocking(&self.file, &bytes).map_err(CommandError::io)
    }
}

fn validate(accelerator: &str) -> Result<(), CommandError> {
    let display = accelerator_to_display(&canonical_accelerator(accelerator));
    if to_shortcut(accelerator).is_none() || !dbd_core::hotkeys::is_complete_combo(&display) {
        return Err(CommandError::HotkeyInvalid { accelerator: display });
    }
    Ok(())
}

fn conflict(conflict: HotkeyConflict) -> CommandError {
    CommandError::HotkeyConflict { conflict }
}

/// Electron accelerator → `global-hotkey` shortcut. `None` for keys the
/// platform layer cannot register. Electron names are case-insensitive.
pub fn to_shortcut(accelerator: &str) -> Option<Shortcut> {
    let tokens: Vec<&str> = accelerator
        .split('+')
        .map(str::trim)
        .map(|token| match token.to_ascii_lowercase().as_str() {
            "commandorcontrol" | "cmdorctrl" | "cmdorcontrol" | "commandorctrl" => "CmdOrCtrl",
            "ctrl" | "control" => "Control",
            "meta" | "super" | "command" | "cmd" => "Super",
            "alt" | "option" => "Alt",
            "return" => "Enter",
            "esc" => "Escape",
            "numsub" => "NumSubtract",
            "nummult" => "NumMultiply",
            "numdiv" => "NumDivide",
            "numdec" => "NumDecimal",
            "medianexttrack" => "MediaTrackNext",
            "mediaprevioustrack" => "MediaTrackPrevious",
            _ => token,
        })
        .collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return None;
    }
    tokens.join("+").parse().ok()
}

fn newly_failed(old: &HotkeysView, new: &HotkeysView) -> Vec<String> {
    let failing = |v: &HotkeysView| -> HashSet<String> {
        v.system
            .iter()
            .filter(|h| matches!(h.issue, Some(HotkeyIssue::Invalid | HotkeyIssue::Unavailable)))
            .map(|h| h.accelerator.clone())
            .chain(
                v.maps
                    .iter()
                    .filter(|h| matches!(h.issue, Some(HotkeyIssue::Invalid | HotkeyIssue::Unavailable)))
                    .map(|h| h.accelerator.clone()),
            )
            .collect()
    };
    let before = failing(old);
    let mut now: Vec<String> = failing(new).into_iter().filter(|a| !before.contains(a)).collect();
    now.sort();
    now.into_iter().map(|a| accelerator_to_display(&a)).collect()
}

fn read_maps(file: &std::path::Path) -> MapHotkeys {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
            tracing::error!(error = %e, "hotkeys: unreadable hotkeys.json, ignoring it");
            MapHotkeys::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => MapHotkeys::new(),
        Err(e) => {
            tracing::error!(error = %e, "hotkeys: cannot read hotkeys.json");
            MapHotkeys::new()
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_the_interface_records_registers() {
        let keys = [
            "A",
            "Z",
            "0",
            "9",
            "F1",
            "F12",
            "Up",
            "Down",
            "Left",
            "Right",
            "Space",
            "Enter",
            "Tab",
            "Backspace",
            "Delete",
            "Insert",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "num0",
            "num9",
            "numadd",
            "numsub",
            "nummult",
            "numdiv",
            "numdec",
            "-",
            "=",
            "[",
            "]",
            "\\",
            ";",
            "'",
            ",",
            ".",
            "/",
            "`",
        ];
        for key in keys {
            for accelerator in [format!("CommandOrControl+Shift+{key}"), format!("Ctrl + Alt + {key}")] {
                assert!(to_shortcut(&accelerator).is_some(), "{accelerator}");
            }
        }
        assert!(to_shortcut("commandorcontrol+shift+p").is_some());
        assert!(to_shortcut("Ctrl+").is_none());
        assert!(to_shortcut("Ctrl+Plus").is_none());
    }

    #[test]
    fn electron_accelerators_translate() {
        for accelerator in [
            "CommandOrControl+P",
            "Ctrl+H",
            "F8",
            "Alt+Shift+1",
            "Ctrl+ArrowUp",
            "CommandOrControl+Num5",
            "Meta+Q",
            "Ctrl+Esc",
            "Ctrl+Return",
            "Ctrl+Minus",
        ] {
            assert!(to_shortcut(accelerator).is_some(), "{accelerator}");
        }
        assert_eq!(to_shortcut("Ctrl+H"), to_shortcut("CommandOrControl+H"));
        for invalid in ["", "Ctrl+", "Ctrl+Plus", "Ctrl+Nope", "Ctrl++H"] {
            assert!(to_shortcut(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn map_hotkeys_round_trip_the_upstream_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hotkeys.json");
        std::fs::write(&file, r#"{"Ctrl+1":{"id":"a","mapKey":"C/R/M.png"}}"#).unwrap();
        let hotkeys = Hotkeys::load(file.clone());
        let settings = Settings::default();

        assert!(matches!(
            hotkeys.save_map(&settings, "Ctrl + H", "C/R/X.png"),
            Err(CommandError::HotkeyConflict { .. })
        ));
        assert!(matches!(
            hotkeys.save_map(&settings, "Ctrl + ", "C/R/X.png"),
            Err(CommandError::HotkeyInvalid { .. })
        ));
        hotkeys.save_map(&settings, "Ctrl + 1", "C/R/N.png").unwrap();
        hotkeys.save_map(&settings, "Alt+2", "C/R/O.png").unwrap();
        let saved: MapHotkeys = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["Ctrl+1"].id, "a", "same accelerator keeps its id");
        assert_eq!(saved["Ctrl+1"].map_key, "C/R/N.png");
        let id = saved["Alt+2"].id.clone();
        hotkeys.delete_map(&id).unwrap();
        assert_eq!(hotkeys.delete_map(&id), Err(CommandError::NotFound));
        assert_eq!(Hotkeys::load(file).inner.lock().unwrap().maps.len(), 1);
    }

    #[test]
    fn system_hotkeys_cannot_take_a_map_hotkey() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hotkeys.json");
        std::fs::write(&file, r#"{"Ctrl+1":{"id":"a","mapKey":"C/R/M.png"}}"#).unwrap();
        let hotkeys = Hotkeys::load(file);
        let settings = Settings::default();
        assert!(matches!(
            hotkeys.check_system(&settings, SystemAction::RotateMap, "CommandOrControl+1"),
            Err(CommandError::HotkeyConflict { .. })
        ));
        assert!(matches!(
            hotkeys.check_system(&settings, SystemAction::RotateMap, "Ctrl+P"),
            Err(CommandError::HotkeyConflict { .. })
        ));
        hotkeys.check_system(&settings, SystemAction::RotateMap, "F9").unwrap();
    }
}
