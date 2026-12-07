//! User settings: schema, defaults, tolerant loading and per-key validated changes.
//!
//! The UI never writes the whole object (a stale copy used to clobber values
//! the backend owns, such as the dragged overlay position): it sends one
//! [`SettingChange`], validated here, and receives the full [`Settings`] back.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::hotkeys::SystemAction;
use crate::overlay::{Corner, Placement};

pub const SIZE_RANGE: std::ops::RangeInclusive<u32> = 50..=500;
pub const OPACITY_RANGE: std::ops::RangeInclusive<f64> = 0.1..=1.0;
const MAX_TEXT_LEN: usize = 200;

/// Language of the game, as the OCR expects it (upstream tesseract-style codes).
pub const OCR_LANGUAGE_ALL: &str = "all";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DetectionMode {
    /// Watches the screen for loading screens.
    #[default]
    Automatic,
    /// Reads the screen only when the detect hotkey is pressed.
    Keybind,
}

/// Language of the app interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    #[default]
    Fr,
    En,
}

/// Every setting. Serialised as camelCase JSON, the upstream file format, so an
/// upstream `settings-app.json` can be imported as is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "flat persisted schema")]
pub struct Settings {
    /// Displayed width of the map, in logical pixels.
    pub size: u32,
    pub position: Corner,
    pub opacity: f64,
    /// Absolute position from a mouse drag instead of corner and glides.
    pub draggable: bool,
    /// Keeps the overlay empty; OBS and the lobby still get maps.
    pub hide_overlay: bool,
    pub minimize_to_tray: bool,
    pub disable_faq_popup: bool,
    /// Degrees, `0 ≤ r < 360`.
    pub rotation: f64,
    /// Index of the overlay display.
    pub monitor: u32,
    /// Dragged overlay position, written by the backend only.
    pub overlay_x: Option<i64>,
    pub overlay_y: Option<i64>,
    /// Placement in percent of the free space; `None` follows `position`.
    pub glide_x: Option<f64>,
    pub glide_y: Option<f64>,
    /// Master switch of automatic detection, in both modes.
    pub map_detection: bool,
    pub ocr_language: String,
    /// Creator whose images detected and shared maps use when available.
    pub preferred_creator: String,
    pub detect_in_customs: bool,
    pub endgame_detection: bool,
    pub detection_mode: DetectionMode,
    pub hotkey_check_lobby: String,
    pub hotkey_toggle_map: String,
    pub hotkey_rotate_map: String,
    pub hotkey_detect_map: String,
    pub ui_language: UiLanguage,
    /// First-run guide completed.
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: 250,
            position: Corner::TopLeft,
            opacity: 0.5,
            draggable: false,
            hide_overlay: false,
            minimize_to_tray: false,
            disable_faq_popup: false,
            rotation: 0.0,
            monitor: 0,
            overlay_x: None,
            overlay_y: None,
            glide_x: None,
            glide_y: None,
            map_detection: false,
            ocr_language: OCR_LANGUAGE_ALL.to_owned(),
            preferred_creator: String::new(),
            detect_in_customs: true,
            endgame_detection: false,
            detection_mode: DetectionMode::Automatic,
            hotkey_check_lobby: SystemAction::CheckLobby.default_accelerator().to_owned(),
            hotkey_toggle_map: SystemAction::ToggleMap.default_accelerator().to_owned(),
            hotkey_rotate_map: SystemAction::RotateMap.default_accelerator().to_owned(),
            hotkey_detect_map: SystemAction::DetectMap.default_accelerator().to_owned(),
            ui_language: UiLanguage::Fr,
            onboarded: false,
        }
    }
}

impl Settings {
    /// Builds settings from a parsed settings file. Every key is read on its
    /// own: a missing or invalid value falls back to its default instead of
    /// discarding the file. Numbers stored as strings (upstream did) are accepted.
    pub fn from_json(map: &Map<String, Value>) -> Self {
        let d = Self::default();
        let num = |k: &str| map.get(k).and_then(loose_f64);
        let flag = |k: &str, def: bool| map.get(k).and_then(Value::as_bool).unwrap_or(def);
        let text = |k: &str, def: &str| {
            map.get(k)
                .and_then(Value::as_str)
                .filter(|s| s.len() <= MAX_TEXT_LEN)
                .map_or_else(|| def.to_owned(), str::to_owned)
        };
        let accel = |k: &str, def: &str| {
            map.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty() && s.len() <= 60)
                .map_or_else(|| def.to_owned(), str::to_owned)
        };
        let percent = |k: &str| num(k).filter(|v| (0.0..=100.0).contains(v));
        Self {
            size: num("size")
                .map(|v| v as u32)
                .filter(|v| SIZE_RANGE.contains(v))
                .unwrap_or(d.size),
            position: map.get("position").map_or(d.position, |v| match v {
                Value::String(s) => Corner::from_loose(s),
                other => Corner::from_loose(&other.to_string()),
            }),
            opacity: num("opacity")
                .filter(|v| OPACITY_RANGE.contains(v))
                .unwrap_or(d.opacity),
            draggable: flag("draggable", d.draggable),
            hide_overlay: flag("hideOverlay", d.hide_overlay),
            minimize_to_tray: flag("minimizeToTray", d.minimize_to_tray),
            disable_faq_popup: flag("disableFaqPopup", d.disable_faq_popup),
            rotation: num("rotation")
                .filter(|v| (0.0..360.0).contains(v))
                .unwrap_or(d.rotation),
            monitor: num("monitor")
                .filter(|v| *v >= 0.0 && v.fract() == 0.0)
                .map_or(d.monitor, |v| v as u32),
            overlay_x: num("overlayX").map(|v| v.round() as i64),
            overlay_y: num("overlayY").map(|v| v.round() as i64),
            glide_x: percent("glideX"),
            glide_y: percent("glideY"),
            map_detection: flag("mapDetection", d.map_detection),
            ocr_language: text("ocrLanguage", &d.ocr_language),
            preferred_creator: text("preferredCreator", &d.preferred_creator),
            detect_in_customs: map.get("detectInCustoms").and_then(Value::as_bool) != Some(false),
            endgame_detection: flag("endgameDetection", d.endgame_detection),
            detection_mode: map
                .get("detectionMode")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            hotkey_check_lobby: accel("hotkeyCheckLobby", &d.hotkey_check_lobby),
            hotkey_toggle_map: accel("hotkeyToggleMap", &d.hotkey_toggle_map),
            hotkey_rotate_map: accel("hotkeyRotateMap", &d.hotkey_rotate_map),
            hotkey_detect_map: accel("hotkeyDetectMap", &d.hotkey_detect_map),
            ui_language: map
                .get("uiLanguage")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            onboarded: flag("onboarded", d.onboarded),
        }
    }

    /// Serialises the settings, keeping unknown keys of `previous` (files
    /// written by other versions keep their extra settings).
    pub fn to_json(&self, previous: &Map<String, Value>) -> Map<String, Value> {
        let mut out = previous.clone();
        if let Ok(Value::Object(fields)) = serde_json::to_value(self) {
            out.extend(fields);
        }
        out
    }

    pub fn placement(&self) -> Placement {
        Placement {
            corner: self.position,
            glide_x: self.glide_x,
            glide_y: self.glide_y,
        }
    }

    pub fn accelerator(&self, action: SystemAction) -> &str {
        match action {
            SystemAction::CheckLobby => &self.hotkey_check_lobby,
            SystemAction::ToggleMap => &self.hotkey_toggle_map,
            SystemAction::RotateMap => &self.hotkey_rotate_map,
            SystemAction::DetectMap => &self.hotkey_detect_map,
        }
    }

    pub fn set_accelerator(&mut self, action: SystemAction, accelerator: String) {
        match action {
            SystemAction::CheckLobby => self.hotkey_check_lobby = accelerator,
            SystemAction::ToggleMap => self.hotkey_toggle_map = accelerator,
            SystemAction::RotateMap => self.hotkey_rotate_map = accelerator,
            SystemAction::DetectMap => self.hotkey_detect_map = accelerator,
        }
    }

    /// Validates and applies a change requested by the UI.
    pub fn apply(&mut self, change: SettingChange) -> Result<(), SettingError> {
        change.validate()?;
        match change {
            SettingChange::Size(v) => self.size = v,
            SettingChange::Position(v) => self.position = v,
            SettingChange::Opacity(v) => self.opacity = v,
            SettingChange::Draggable(v) => self.draggable = v,
            SettingChange::HideOverlay(v) => self.hide_overlay = v,
            SettingChange::MinimizeToTray(v) => self.minimize_to_tray = v,
            SettingChange::DisableFaqPopup(v) => self.disable_faq_popup = v,
            SettingChange::Rotation(v) => self.rotation = v,
            SettingChange::Monitor(v) => self.monitor = v,
            SettingChange::GlideX(v) => self.glide_x = v,
            SettingChange::GlideY(v) => self.glide_y = v,
            SettingChange::MapDetection(v) => self.map_detection = v,
            SettingChange::OcrLanguage(v) => self.ocr_language = v,
            SettingChange::PreferredCreator(v) => self.preferred_creator = v,
            SettingChange::DetectInCustoms(v) => self.detect_in_customs = v,
            SettingChange::EndgameDetection(v) => self.endgame_detection = v,
            SettingChange::DetectionMode(v) => self.detection_mode = v,
            SettingChange::UiLanguage(v) => self.ui_language = v,
            SettingChange::Onboarded(v) => self.onboarded = v,
        }
        Ok(())
    }
}

/// Accepts a JSON number or a numeric string (upstream sliders stored strings).
fn loose_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

/// A change the UI may request. Backend-owned values (dragged position,
/// hotkey accelerators, lobby identity) are deliberately absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub enum SettingChange {
    Size(u32),
    Position(Corner),
    Opacity(f64),
    Draggable(bool),
    HideOverlay(bool),
    MinimizeToTray(bool),
    DisableFaqPopup(bool),
    Rotation(f64),
    Monitor(u32),
    GlideX(Option<f64>),
    GlideY(Option<f64>),
    MapDetection(bool),
    OcrLanguage(String),
    PreferredCreator(String),
    DetectInCustoms(bool),
    EndgameDetection(bool),
    DetectionMode(DetectionMode),
    UiLanguage(UiLanguage),
    Onboarded(bool),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[error("invalid value for {key}")]
pub struct SettingError {
    pub key: String,
}

impl SettingChange {
    pub fn validate(&self) -> Result<(), SettingError> {
        let ok = match self {
            Self::Size(v) => SIZE_RANGE.contains(v),
            Self::Opacity(v) => OPACITY_RANGE.contains(v),
            Self::Rotation(v) => (0.0..360.0).contains(v),
            Self::GlideX(v) | Self::GlideY(v) => v.is_none_or(|v| (0.0..=100.0).contains(&v)),
            Self::OcrLanguage(v) | Self::PreferredCreator(v) => v.len() <= MAX_TEXT_LEN,
            _ => true,
        };
        if ok {
            Ok(())
        } else {
            let key = serde_json::to_value(self)
                .ok()
                .and_then(|v| v.get("key").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default();
            Err(SettingError { key })
        }
    }

    /// Whether the change moves or restyles the overlay, so the current map
    /// must be re-applied.
    pub fn affects_overlay(&self) -> bool {
        matches!(
            self,
            Self::Size(_)
                | Self::Position(_)
                | Self::Opacity(_)
                | Self::Draggable(_)
                | Self::HideOverlay(_)
                | Self::Rotation(_)
                | Self::Monitor(_)
                | Self::GlideX(_)
                | Self::GlideY(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: &Value) -> Settings {
        Settings::from_json(v.as_object().unwrap())
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse(&json!({})), Settings::default());
    }

    #[test]
    fn upstream_files_load_including_stringly_numbers() {
        let s = parse(&json!({
            "size": "300", "position": "4", "opacity": "0.8", "rotation": 90, "monitor": 1,
            "glideX": 25, "glideY": null, "overlayX": 12.4, "mapDetection": true, "ocrLanguage": "fra",
            "detectInCustoms": null, "detectionMode": "keybind", "hotkeyToggleMap": "Alt+M",
            "token": "secret", "id": "abc"
        }));
        assert_eq!(s.size, 300);
        assert_eq!(s.position, Corner::BottomRight);
        assert!((s.opacity - 0.8).abs() < f64::EPSILON);
        assert_eq!(s.monitor, 1);
        assert_eq!((s.glide_x, s.glide_y), (Some(25.0), None));
        assert_eq!(s.overlay_x, Some(12));
        assert!(s.map_detection && s.detect_in_customs);
        assert_eq!(s.detection_mode, DetectionMode::Keybind);
        assert_eq!(s.hotkey_toggle_map, "Alt+M");
    }

    #[test]
    fn invalid_values_fall_back_one_by_one() {
        let s = parse(
            &json!({"size": 9000, "opacity": "x", "rotation": 360, "monitor": -1, "glideX": 101, "draggable": "yes"}),
        );
        let d = Settings::default();
        assert_eq!(
            (s.size, s.opacity, s.rotation, s.monitor),
            (d.size, d.opacity, d.rotation, d.monitor)
        );
        assert_eq!(s.glide_x, None);
        assert!(!s.draggable);
    }

    #[test]
    fn unknown_keys_survive_a_save() {
        let previous = json!({"legacy": 1, "size": 100});
        let out = Settings::default().to_json(previous.as_object().unwrap());
        assert_eq!(out["legacy"], json!(1));
        assert_eq!(out["size"], json!(250));
    }

    #[test]
    fn changes_are_validated() {
        let mut s = Settings::default();
        assert!(s.apply(SettingChange::Size(500)).is_ok());
        assert_eq!(s.apply(SettingChange::Size(501)).unwrap_err().key, "size");
        assert!(s.apply(SettingChange::Opacity(0.05)).is_err());
        assert!(s.apply(SettingChange::Rotation(360.0)).is_err());
        assert!(s.apply(SettingChange::GlideX(None)).is_ok());
        assert_eq!(s.apply(SettingChange::GlideY(Some(-1.0))).unwrap_err().key, "glideY");
        assert_eq!(s.size, 500);
    }

    #[test]
    fn changes_travel_as_key_value_json() {
        let c: SettingChange = serde_json::from_value(json!({"key": "glideX", "value": 40.0})).unwrap();
        assert_eq!(c, SettingChange::GlideX(Some(40.0)));
        let c: SettingChange = serde_json::from_value(json!({"key": "detectionMode", "value": "keybind"})).unwrap();
        assert_eq!(c, SettingChange::DetectionMode(DetectionMode::Keybind));
    }
}
