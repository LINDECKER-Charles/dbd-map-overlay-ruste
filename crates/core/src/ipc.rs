//! Contract between the Tauri backend and the Leptos UI. Both sides compile
//! these types, so a renamed field breaks the build instead of the app.
//!
//! Conventions:
//! - a command takes at most one argument, always named `args` on the wire;
//! - the backend owns every piece of state that must survive the main window
//!   being hidden (player, lobby polling, detection, hotkeys); the UI reads
//!   snapshots and follows the matching event;
//! - nothing user-facing is phrased here: the UI localises codes and data.

use serde::{Deserialize, Serialize};

use crate::catalog::MapEntry;
use crate::hotkeys::{HotkeyConflict, SystemAction};
use crate::settings::DetectionMode;

/// Command names, UI → backend.
pub mod cmd {
    pub const APP_INFO: &str = "app_info";
    pub const GET_DISPLAYS: &str = "get_displays";
    pub const STARTUP_STATE: &str = "startup_state";
    pub const OPEN_EXTERNAL: &str = "open_external";
    pub const SAVE_DEBUG_LOG: &str = "save_debug_log";

    pub const GET_SETTINGS: &str = "get_settings";
    pub const SET_SETTING: &str = "set_setting";

    pub const GET_LIBRARY: &str = "get_library";
    pub const SYNC_MAPS: &str = "sync_maps";
    /// Raw body: the image bytes; header [`super::CUSTOM_NAME_HEADER`]: the
    /// percent-encoded map name.
    pub const ADD_CUSTOM_MAP: &str = "add_custom_map";
    pub const DELETE_CUSTOM_MAP: &str = "delete_custom_map";

    pub const PLAYER_STATE: &str = "player_state";
    pub const SHOW_MAP: &str = "show_map";
    pub const TOGGLE_MAP: &str = "toggle_map";
    pub const SET_PREVIEW: &str = "set_preview";
    pub const SET_POSITIONING: &str = "set_positioning";
    pub const SET_GALLERY_CREATOR: &str = "set_gallery_creator";
    pub const OPEN_OBS: &str = "open_obs";

    pub const DETECTION_STATE: &str = "detection_state";
    pub const SET_DETECTION_ENABLED: &str = "set_detection_enabled";

    pub const LOBBY_STATE: &str = "lobby_state";
    pub const LOBBY_CREATE: &str = "lobby_create";
    pub const LOBBY_JOIN: &str = "lobby_join";
    pub const LOBBY_SET_OPEN: &str = "lobby_set_open";
    pub const LOBBY_LEAVE: &str = "lobby_leave";
    pub const LOBBY_REFRESH: &str = "lobby_refresh";

    pub const HOTKEYS_STATE: &str = "hotkeys_state";
    pub const SAVE_MAP_HOTKEY: &str = "save_map_hotkey";
    pub const DELETE_MAP_HOTKEY: &str = "delete_map_hotkey";
    pub const SAVE_SYSTEM_HOTKEY: &str = "save_system_hotkey";
    pub const RESET_SYSTEM_HOTKEY: &str = "reset_system_hotkey";
    /// Global hotkeys are paused while the UI records a key combination.
    pub const SUSPEND_HOTKEYS: &str = "suspend_hotkeys";

    pub const GET_DOC: &str = "get_doc";
    pub const PICK_DIRECTORY: &str = "pick_directory";
    pub const CREATE_STREAMDECK: &str = "create_streamdeck";

    pub const UPDATE_STATE: &str = "update_state";
    pub const INSTALL_UPDATE: &str = "install_update";
}

/// Event names, backend → UI. Each carries the full snapshot named after it.
pub mod event {
    /// [`crate::settings::Settings`]
    pub const SETTINGS: &str = "settings-updated";
    /// [`super::StartupState`]
    pub const STARTUP: &str = "startup-updated";
    /// [`super::Library`]
    pub const LIBRARY: &str = "library-updated";
    /// [`super::PlayerState`]
    pub const PLAYER: &str = "player-updated";
    /// [`super::DetectionState`]
    pub const DETECTION: &str = "detection-updated";
    /// [`super::LobbyView`]
    pub const LOBBY: &str = "lobby-updated";
    /// [`super::HotkeysView`]
    pub const HOTKEYS: &str = "hotkeys-updated";
    /// [`super::UpdateStatus`]
    pub const UPDATE: &str = "update-updated";
    /// [`super::Notice`], one-off messages for toasts.
    pub const NOTICE: &str = "notice";
}

/// Header carrying the name of an uploaded custom map.
pub const CUSTOM_NAME_HEADER: &str = "x-map-name";
/// Upstream limit on imported images.
pub const MAX_CUSTOM_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// Game languages the OCR reads (upstream tesseract-style codes), in menu order.
pub const OCR_LANGUAGES: [&str; 14] = [
    "eng", "deu", "fra", "spa", "ita", "por", "rus", "pol", "tur", "jpn", "kor", "chi_sim", "chi_tra", "tha",
];

// ---------------------------------------------------------------- app

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub platform: Platform,
    /// Linux Wayland session: dragging the overlay does not work there.
    pub wayland: bool,
    /// Origin of the `dbdimg` scheme on this platform.
    pub image_origin: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub index: u32,
    /// OS-provided name when readable.
    pub name: Option<String>,
    /// Physical pixels.
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenExternalArgs {
    /// `http(s)` only; anything else is refused.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDebugLogArgs {
    /// The UI's own recent log lines.
    pub ui_log: String,
}

/// What the app is doing before the gallery can be shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StartupState {
    Starting,
    CheckingCatalog,
    Downloading { name: String, done: u32, total: u32 },
    LoadingMaps,
    Thumbnails { done: u32, total: u32 },
    Ready,
}

// ---------------------------------------------------------------- library

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    /// Custom maps first, then synced maps, in catalogue order.
    pub entries: Vec<MapEntry>,
    /// Bumped on every custom map change (image URL cache-buster).
    pub custom_version: u64,
    /// The map folders could not be read.
    pub load_error: Option<String>,
    pub last_sync: Option<SyncSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SyncSummary {
    Ok {
        downloaded: u32,
        failed: u32,
        deleted: u32,
        /// Unix milliseconds.
        at: u64,
    },
    /// Nothing was changed locally; the gallery shows the maps on disk.
    Failed { offline: bool, detail: String, at: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteCustomMapArgs {
    pub path: String,
}

// ---------------------------------------------------------------- player

/// Who put the current map on the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PickOrigin {
    /// Gallery click or map hotkey: stops automatic detection for this match.
    User,
    Detector,
    Lobby,
    /// `show-map=` command line (Stream Deck).
    External,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Showing {
    Map {
        entry: MapEntry,
        origin: PickOrigin,
    },
    /// Image shared by a lobby member, not in the local catalogue.
    LobbyCustom,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "independent flags of a snapshot")]
pub struct PlayerState {
    /// `None`: nothing on the overlay.
    pub showing: Option<Showing>,
    /// A hidden map can be shown again.
    pub can_show_again: bool,
    /// The overlay shows the sample image while its settings are open.
    pub preview: bool,
    /// The overlay catches the mouse to be dragged.
    pub positioning: bool,
    /// A map is up but the overlay holds it back until the game runs: it only
    /// draws over the game, the preview and positioning aside.
    pub awaiting_game: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowMapArgs {
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleArgs {
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GalleryCreatorArgs {
    /// `""` = all creators.
    pub creator: String,
}

// ---------------------------------------------------------------- detection

/// OCR failure categories (same wire names as the detector's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OcrFailure {
    /// Windows: the Visual C++ runtime is missing.
    OcrNativeLoadFailed,
    OcrModelDownloadFailed,
    OcrModelCorrupt,
    OcrWorkerFailed,
    OcrError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ModelStatus {
    Downloading {
        model_id: String,
        received: u64,
        total: u64,
    },
    Ready,
    Error {
        code: OcrFailure,
        model_id: Option<String>,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum KeybindStatus {
    Scanning,
    Matched,
    NotFound { reason: NotFoundReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum NotFoundReason {
    NoMapTitle,
    AutoDetectOff,
    GameNotFound,
    Other { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastDetection {
    /// `Realm/Map` as read on screen.
    pub key: String,
    /// Local map shown for it, if any.
    pub path: Option<String>,
    /// The preferred creator has no copy: this creator's was used.
    pub fallback_creator: Option<String>,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionState {
    /// The master switch (`mapDetection`).
    pub enabled: bool,
    /// A detector loop or the keybind listener is active.
    pub running: bool,
    pub mode: DetectionMode,
    pub language: String,
    pub model: Option<ModelStatus>,
    pub keybind: Option<KeybindStatus>,
    pub last: Option<LastDetection>,
}

// ---------------------------------------------------------------- lobby

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LobbyOp {
    Create,
    Join,
    SetOpen,
    Leave,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LobbyHealth {
    Unknown,
    Ok,
    /// The last poll failed; the next one retries.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyView {
    pub joined: bool,
    pub code: Option<String>,
    /// This user created the lobby (may open/close it).
    pub owner: bool,
    pub open: bool,
    pub busy: Option<LobbyOp>,
    pub health: LobbyHealth,
    /// Unix milliseconds of the last successful poll.
    pub last_poll: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyJoinArgs {
    /// Digits only; the backend validates.
    pub code: String,
}

// ---------------------------------------------------------------- hotkeys

/// Why a hotkey is not active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HotkeyIssue {
    /// The key combination cannot be expressed as a global shortcut.
    Invalid,
    /// The OS refused it (another app owns it).
    Unavailable,
    /// Shadowed by a system hotkey.
    Shadowed { action: SystemAction },
    /// `detect-map` outside keybind mode, on purpose.
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHotkeyView {
    pub action: SystemAction,
    pub accelerator: String,
    pub default_accelerator: String,
    pub issue: Option<HotkeyIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapHotkeyView {
    pub id: String,
    pub accelerator: String,
    /// `Creator/Realm/Map.png`.
    pub map_key: String,
    pub issue: Option<HotkeyIssue>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeysView {
    pub system: Vec<SystemHotkeyView>,
    pub maps: Vec<MapHotkeyView>,
    pub suspended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMapHotkeyArgs {
    /// Display form (`Ctrl + 1`) or accelerator (`CommandOrControl+1`).
    pub accelerator: String,
    pub map_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteMapHotkeyArgs {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSystemHotkeyArgs {
    pub action: SystemAction,
    pub accelerator: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetSystemHotkeyArgs {
    pub action: SystemAction,
}

// ---------------------------------------------------------------- docs, Stream Deck, updates

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocPage {
    Faq,
    Changelog,
    Credits,
    Privacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetDocArgs {
    pub page: DocPage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamDeckInstall {
    /// Written to StreamController's flatpak data folder.
    Flatpak,
    /// Written to a folder picked with [`cmd::PICK_DIRECTORY`].
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeckArgs {
    pub install: StreamDeckInstall,
    pub output_dir: Option<String>,
    pub button_count: u32,
    /// Command the buttons run; defaults to this app's binary name.
    pub command_prefix: Option<String>,
    /// The creator whose realms and maps become pages.
    pub creator: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeckResult {
    pub pages: u32,
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Downloading {
        version: String,
        percent: Option<u8>,
    },
    /// Installed on the next restart, or now with [`cmd::INSTALL_UPDATE`].
    Ready {
        version: String,
    },
    Failed {
        detail: String,
    },
}

// ---------------------------------------------------------------- notices and errors

/// One-off events worth a toast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Notice {
    MapDetected {
        path: String,
        fallback_creator: Option<String>,
    },
    /// A map was read on screen but no local image matches it.
    DetectedWithoutImage {
        key: String,
    },
    MatchEnded,
    DetectingNow,
    NothingDetected {
        reason: NotFoundReason,
    },
    HotkeyFailed {
        accelerator: String,
    },
    LobbyUnreachable,
    SyncFailed {
        offline: bool,
    },
}

/// Error of any command. The UI picks the message from the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CommandError {
    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },
    #[error("invalid value for setting {key}")]
    InvalidSetting { key: String },
    #[error("not found")]
    NotFound,
    #[error("not an image")]
    NotAnImage,
    #[error("image too large")]
    TooLarge,
    #[error("a game language is required")]
    LanguageRequired,
    #[error("hotkey conflict: {conflict}")]
    HotkeyConflict { conflict: HotkeyConflict },
    #[error("invalid hotkey {accelerator}")]
    HotkeyInvalid { accelerator: String },
    #[error("network error: {detail}")]
    Network { detail: String },
    #[error("the lobby server refused the request")]
    LobbyRejected,
    #[error("not in a lobby")]
    NotInLobby,
    #[error("i/o error: {detail}")]
    Io { detail: String },
    #[error("{detail}")]
    Internal { detail: String },
}

impl CommandError {
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::InvalidInput { detail: detail.into() }
    }

    pub fn io(e: impl std::fmt::Display) -> Self {
        Self::Io { detail: e.to_string() }
    }

    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::Internal { detail: e.to_string() }
    }
}

/// Thumbnail key of a catalogue entry under the `thumb` image kind. The
/// format (JPEG or WebP) depends on transparency; the server sniffs it.
pub fn thumb_key(entry: &MapEntry) -> String {
    let source = match entry.source {
        crate::catalog::MapSource::Photo => "photo",
        crate::catalog::MapSource::Custom => "custom",
    };
    format!("{source}{}.thumb", entry.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn errors_travel_as_tagged_codes() {
        let e = CommandError::HotkeyConflict {
            conflict: HotkeyConflict::MapHotkey {
                display: "Ctrl + 1".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({"code": "hotkeyConflict", "conflict": {"kind": "mapHotkey", "display": "Ctrl + 1"}})
        );
        assert_eq!(
            serde_json::to_value(CommandError::LanguageRequired).unwrap(),
            json!({"code": "languageRequired"})
        );
    }

    #[test]
    fn states_are_tagged() {
        assert_eq!(
            serde_json::to_value(StartupState::Thumbnails { done: 1, total: 2 }).unwrap(),
            json!({"phase": "thumbnails", "done": 1, "total": 2})
        );
        assert_eq!(
            serde_json::to_value(ModelStatus::Downloading {
                model_id: "m".into(),
                received: 1,
                total: 2
            })
            .unwrap(),
            json!({"state": "downloading", "modelId": "m", "received": 1, "total": 2})
        );
    }

    #[test]
    fn thumbnails_mirror_the_source_folders() {
        let entry = MapEntry {
            path: "/C/R/M.png".into(),
            source: crate::catalog::MapSource::Photo,
            creator: "C".into(),
            realm: "R".into(),
            map: "M.png".into(),
            base: "M".into(),
        };
        assert_eq!(thumb_key(&entry), "photo/C/R/M.png.thumb");
    }
}
