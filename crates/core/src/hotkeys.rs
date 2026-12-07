//! Global hotkeys: the four system actions, per-map hotkeys and the
//! accelerator normalisation used for conflict checks.
//!
//! Accelerators use the Electron syntax (`CommandOrControl+P`, `F8`), which is
//! also what the upstream settings and `hotkeys.json` files contain.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemAction {
    CheckLobby,
    ToggleMap,
    RotateMap,
    /// Registered only in keybind detection mode: a global shortcut swallows
    /// the key for the game.
    DetectMap,
}

impl SystemAction {
    pub const ALL: [Self; 4] = [Self::CheckLobby, Self::ToggleMap, Self::RotateMap, Self::DetectMap];

    pub fn id(self) -> &'static str {
        match self {
            Self::CheckLobby => "check-lobby",
            Self::ToggleMap => "toggle-map",
            Self::RotateMap => "rotate-map",
            Self::DetectMap => "detect-map",
        }
    }

    /// F8 for detection: DBD binds no F key, whereas Ctrl/Shift combos would
    /// fire while crouching or sprinting.
    pub fn default_accelerator(self) -> &'static str {
        match self {
            Self::CheckLobby => "CommandOrControl+P",
            Self::ToggleMap => "CommandOrControl+H",
            Self::RotateMap => "CommandOrControl+R",
            Self::DetectMap => "F8",
        }
    }
}

/// A hotkey that puts a given map on the overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapHotkey {
    pub id: String,
    /// `Creator/Realm/Map.png`.
    pub map_key: String,
}

/// Content of `hotkeys.json`: accelerator as typed → map hotkey.
pub type MapHotkeys = IndexMap<String, MapHotkey>;

/// `Ctrl + H` / `Ctrl+H` / `CommandOrControl+H` → `CommandOrControl+H`.
/// Case-sensitive, like upstream: `ctrl+h` stays distinct.
pub fn canonical_accelerator(accelerator: &str) -> String {
    let joined = accelerator.split('+').map(str::trim).collect::<Vec<_>>().join("+");
    joined
        .replacen("Ctrl", "CommandOrControl", 1)
        .replacen("Cmd", "CommandOrControl", 1)
        .replacen("CommandOrControl+CommandOrControl", "CommandOrControl", 1)
        .trim()
        .to_owned()
}

/// `CommandOrControl+Shift+P` → `Ctrl + Shift + P`.
pub fn accelerator_to_display(accelerator: &str) -> String {
    let mut out = accelerator.to_owned();
    for (from, to) in [("CommandOrControl", "Ctrl"), ("Command", "Cmd"), ("Control", "Ctrl")] {
        out = out.replacen(from, to, 1);
    }
    out.split('+').map(str::trim).collect::<Vec<_>>().join(" + ")
}

const MODIFIERS: [&str; 4] = ["Ctrl", "Meta", "Alt", "Shift"];

/// Display form of a key press: modifiers in a fixed order, then the key
/// (single characters upper-cased). Modifier-only presses yield an incomplete
/// combo such as `Ctrl + `.
#[expect(clippy::fn_params_excessive_bools, reason = "mirrors KeyboardEvent's modifier flags")]
pub fn combo_from_key_event(ctrl: bool, meta: bool, alt: bool, shift: bool, key: &str) -> String {
    let mut parts: Vec<String> = MODIFIERS
        .iter()
        .zip([ctrl, meta, alt, shift])
        .filter(|(_, on)| *on)
        .map(|(m, _)| (*m).to_owned())
        .collect();
    let key = match key {
        "Control" | "Meta" | "Alt" | "Shift" | "AltGraph" => String::new(),
        k if k.starts_with("Control") || k.starts_with("Meta") || k.starts_with("Alt") || k.starts_with("Shift") => {
            String::new()
        }
        " " => "Space".to_owned(),
        k => key_name(k),
    };
    parts.push(key);
    parts.join(" + ")
}

/// Layout-independent key name: accepts `KeyboardEvent.code` values
/// (`KeyA`, `Digit1`) as well as `key` values, so an AZERTY `&` is still `1`.
pub fn key_name(key: &str) -> String {
    if let Some(letter) = key.strip_prefix("Key").filter(|l| l.len() == 1) {
        return letter.to_ascii_uppercase();
    }
    if let Some(digit) = key.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return digit.to_owned();
    }
    if key.chars().count() == 1 {
        return key.to_uppercase();
    }
    key.to_owned()
}

/// A combo can be saved once it ends with a non-modifier key.
pub fn is_complete_combo(display: &str) -> bool {
    display
        .rsplit(" + ")
        .next()
        .is_some_and(|last| !last.trim().is_empty() && !MODIFIERS.contains(&last.trim()))
}

/// Why a hotkey cannot be saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HotkeyConflict {
    #[error("{display} is already bound to {action:?}")]
    SystemAction { display: String, action: SystemAction },
    #[error("{display} is already used by a map hotkey")]
    MapHotkey { display: String },
}

/// Accelerators currently bound to system actions, by action.
pub trait SystemBindings {
    fn accelerator(&self, action: SystemAction) -> &str;
}

impl SystemBindings for crate::settings::Settings {
    fn accelerator(&self, action: SystemAction) -> &str {
        crate::settings::Settings::accelerator(self, action)
    }
}

/// A map hotkey may not reuse any system accelerator, active or not.
pub fn check_map_hotkey(bindings: &impl SystemBindings, accelerator: &str) -> Result<(), HotkeyConflict> {
    let canonical = canonical_accelerator(accelerator);
    SystemAction::ALL
        .into_iter()
        .find(|a| canonical_accelerator(bindings.accelerator(*a)) == canonical)
        .map_or(Ok(()), |action| {
            Err(HotkeyConflict::SystemAction {
                display: accelerator_to_display(accelerator),
                action,
            })
        })
}

/// A system accelerator may not reuse another action's nor a map hotkey's.
pub fn check_system_hotkey(
    bindings: &impl SystemBindings,
    maps: &MapHotkeys,
    action: SystemAction,
    accelerator: &str,
) -> Result<(), HotkeyConflict> {
    let canonical = canonical_accelerator(accelerator);
    let display = accelerator_to_display(accelerator);
    if let Some(other) = SystemAction::ALL
        .into_iter()
        .filter(|a| *a != action)
        .find(|a| canonical_accelerator(bindings.accelerator(*a)) == canonical)
    {
        return Err(HotkeyConflict::SystemAction { display, action: other });
    }
    if maps.keys().any(|k| canonical_accelerator(k) == canonical) {
        return Err(HotkeyConflict::MapHotkey { display });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn canonical_form_matches_upstream_display_to_accelerator() {
        assert_eq!(canonical_accelerator("Ctrl + H"), "CommandOrControl+H");
        assert_eq!(canonical_accelerator("Ctrl+H"), "CommandOrControl+H");
        assert_eq!(canonical_accelerator("CommandOrControl+H"), "CommandOrControl+H");
        assert_eq!(canonical_accelerator("Ctrl + Cmd + K"), "CommandOrControl+K");
        assert_eq!(canonical_accelerator("F8"), "F8");
        assert_ne!(canonical_accelerator("ctrl+h"), canonical_accelerator("Ctrl+H"));
    }

    #[test]
    fn display_form_matches_upstream() {
        assert_eq!(accelerator_to_display("CommandOrControl+Shift+P"), "Ctrl + Shift + P");
        assert_eq!(accelerator_to_display("Control+Alt+X"), "Ctrl + Alt + X");
        assert_eq!(accelerator_to_display("F8"), "F8");
        assert_eq!(accelerator_to_display(""), "");
    }

    #[test]
    fn key_events_become_ordered_combos() {
        assert_eq!(combo_from_key_event(true, false, false, true, "p"), "Ctrl + Shift + P");
        assert_eq!(combo_from_key_event(false, false, false, false, "F8"), "F8");
        assert_eq!(
            combo_from_key_event(true, false, true, false, "ArrowUp"),
            "Ctrl + Alt + ArrowUp"
        );
        assert_eq!(combo_from_key_event(true, false, false, false, "Digit1"), "Ctrl + 1");
        assert_eq!(combo_from_key_event(false, false, true, false, "KeyQ"), "Alt + Q");
        assert_eq!(
            combo_from_key_event(true, false, false, false, "ControlLeft"),
            "Ctrl + "
        );
        let partial = combo_from_key_event(true, false, false, false, "Control");
        assert_eq!(partial, "Ctrl + ");
        assert!(!is_complete_combo(&partial));
        assert!(is_complete_combo("Ctrl + P"));
        assert!(!is_complete_combo(""));
    }

    #[test]
    fn map_hotkeys_cannot_shadow_any_system_action() {
        let s = Settings::default();
        assert_eq!(
            check_map_hotkey(&s, "Ctrl+H"),
            Err(HotkeyConflict::SystemAction {
                display: "Ctrl + H".into(),
                action: SystemAction::ToggleMap
            })
        );
        assert!(matches!(
            check_map_hotkey(&s, "F8"),
            Err(HotkeyConflict::SystemAction {
                action: SystemAction::DetectMap,
                ..
            })
        ));
        assert!(check_map_hotkey(&s, "Ctrl+1").is_ok());
    }

    #[test]
    fn system_hotkeys_check_other_actions_and_map_hotkeys() {
        let s = Settings::default();
        let mut maps = MapHotkeys::new();
        maps.insert(
            "Ctrl+1".into(),
            MapHotkey {
                id: "a".into(),
                map_key: "C/R/M.png".into(),
            },
        );
        assert!(check_system_hotkey(&s, &maps, SystemAction::ToggleMap, "Ctrl+H").is_ok());
        assert!(matches!(
            check_system_hotkey(&s, &maps, SystemAction::ToggleMap, "CommandOrControl+P"),
            Err(HotkeyConflict::SystemAction {
                action: SystemAction::CheckLobby,
                ..
            })
        ));
        assert!(matches!(
            check_system_hotkey(&s, &maps, SystemAction::DetectMap, "Ctrl + 1"),
            Err(HotkeyConflict::MapHotkey { .. })
        ));
    }

    #[test]
    fn hotkeys_file_round_trips() {
        let raw = r#"{"Ctrl+1":{"id":"x","mapKey":"EagerFace/The Game/The Game.png"}}"#;
        let maps: MapHotkeys = serde_json::from_str(raw).unwrap();
        assert_eq!(maps["Ctrl+1"].map_key, "EagerFace/The Game/The Game.png");
        assert_eq!(serde_json::to_string(&maps).unwrap(), raw);
    }
}
