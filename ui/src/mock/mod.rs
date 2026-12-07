//! Simulated backend for browser development (debug builds only). It answers
//! at the JSON boundary of [`crate::ipc`], with the same arguments, snapshots,
//! events and error codes as the Tauri commands, so the whole UI runs in a
//! browser at `trunk serve`.
//!
//! Scenarios come from the hash query: `#/maps?mock=empty,offline`.
//! `startup` (stays on the download phase), `empty`, `offline`, `loaderror`,
//! `detecting`, `modelerror`, `lobby`, `update`, `notices`, `tip`, `en`,
//! `large` (about 240 maps), `welcome` (first run).

mod docs;
mod fixtures;

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use dbd_core::hotkeys::{
    HotkeyConflict, MapHotkey, MapHotkeys, SystemAction, accelerator_to_display, check_map_hotkey, check_system_hotkey,
};
use dbd_core::ipc::{
    AppInfo, CommandError, DeleteCustomMapArgs, DeleteMapHotkeyArgs, DetectionState, DisplayInfo, GalleryCreatorArgs,
    GetDocArgs, HotkeyIssue, HotkeysView, LastDetection, Library, LobbyHealth, LobbyJoinArgs, LobbyOp, LobbyView,
    MapHotkeyView, ModelStatus, Notice, OcrFailure, PickOrigin, Platform, PlayerState, ResetSystemHotkeyArgs,
    SaveMapHotkeyArgs, SaveSystemHotkeyArgs, ShowMapArgs, Showing, StartupState, StreamDeckArgs, StreamDeckResult,
    SyncSummary, SystemHotkeyView, ToggleArgs, UpdateStatus, cmd, event, thumb_key,
};
use dbd_core::settings::{OCR_LANGUAGE_ALL, SettingChange, Settings};
use dbd_core::{Catalog, CreatorFallback, MapEntry, MapSource, logical_map_key_from_path};
use leptos::prelude::set_timeout;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::format::now_ms;
use crate::route::hash_param;

/// Custom map names and the fixture they reuse.
const CUSTOM_SAMPLES: [(&str, usize); 2] = [("Coal Tower callouts", 7), ("Gas Heaven — team notes", 21)];

type Handler = std::rc::Rc<dyn Fn(Value)>;

struct Backend {
    scenarios: Vec<String>,
    settings: Settings,
    startup: StartupState,
    entries: Vec<MapEntry>,
    custom_version: u64,
    last_sync: Option<SyncSummary>,
    load_error: Option<String>,
    player: PlayerState,
    last_shown: Option<MapEntry>,
    detection: DetectionState,
    lobby: LobbyView,
    map_hotkeys: MapHotkeys,
    next_id: u64,
    suspended: bool,
    update: UpdateStatus,
    /// Object URLs by image key (catalogue path and thumbnail key).
    images: HashMap<String, String>,
    listeners: HashMap<&'static str, Vec<Handler>>,
}

thread_local! {
    static BACKEND: RefCell<Option<Backend>> = const { RefCell::new(None) };
}

fn blob_url(bytes: &[u8], mime: &str) -> String {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(mime);
    web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .ok()
        .and_then(|blob| web_sys::Url::create_object_url_with_blob(&blob).ok())
        .unwrap_or_default()
}

fn has(b: &Backend, scenario: &str) -> bool {
    b.scenarios.iter().any(|s| s == scenario)
}

fn new_backend() -> Backend {
    let scenarios: Vec<String> = hash_param("mock")
        .map(|s| s.split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    let empty = scenarios.iter().any(|s| s == "empty");
    let mut images = HashMap::new();
    let mut entries = Vec::new();
    if !empty {
        // Two fixtures double as custom maps, so that screen has content too.
        let customs: Vec<String> = CUSTOM_SAMPLES.iter().map(|(name, _)| format!("/{name}.webp")).collect();
        // `large`: each fixture again under five mirror creators (~240 maps),
        // the size of the real library.
        let mirrors = if scenarios.iter().any(|s| s == "large") { 5 } else { 0 };
        let mut photos: Vec<(String, &[u8])> = Vec::new();
        for (path, bytes) in fixtures::MAPS {
            photos.push(((*path).to_owned(), bytes));
            let (creator, rest) = path.trim_start_matches('/').split_once('/').unwrap_or_default();
            for k in 1..=mirrors {
                photos.push((format!("/{creator} mirror {k}/{rest}"), bytes));
            }
        }
        let catalog = Catalog::new(customs, photos.iter().map(|(p, _)| p.clone()));
        for entry in catalog.entries() {
            let bytes = match entry.source {
                MapSource::Custom => CUSTOM_SAMPLES
                    .iter()
                    .find(|(name, _)| entry.path == format!("/{name}.webp"))
                    .map(|(_, fixture)| fixtures::MAPS[*fixture].1),
                MapSource::Photo => photos.iter().find(|(p, _)| *p == entry.path).map(|(_, b)| *b),
            };
            let Some(bytes) = bytes else { continue };
            let url = blob_url(bytes, "image/webp");
            images.insert(thumb_key(entry), url.clone());
            images.insert(entry.path.clone(), url);
            entries.push(entry.clone());
        }
    }
    let mut settings = Settings {
        ocr_language: OCR_LANGUAGE_ALL.to_owned(),
        // The startup tip covers screenshots; `?mock=tip` brings it back.
        disable_faq_popup: !scenarios.iter().any(|s| s == "tip"),
        onboarded: !scenarios.iter().any(|s| s == "welcome"),
        ui_language: if scenarios.iter().any(|s| s == "en") {
            dbd_core::settings::UiLanguage::En
        } else {
            dbd_core::settings::UiLanguage::Fr
        },
        ..Settings::default()
    };
    let mut detection = DetectionState {
        enabled: false,
        running: false,
        mode: settings.detection_mode,
        language: settings.ocr_language.clone(),
        model: None,
        keybind: None,
        last: None,
    };
    if scenarios.iter().any(|s| s == "detecting" || s == "modelerror") {
        settings.map_detection = true;
        "fra".clone_into(&mut settings.ocr_language);
        "Hens333".clone_into(&mut settings.preferred_creator);
        detection.enabled = true;
        detection.running = true;
        "fra".clone_into(&mut detection.language);
        detection.model = Some(if scenarios.iter().any(|s| s == "modelerror") {
            ModelStatus::Error {
                code: OcrFailure::OcrNativeLoadFailed,
                model_id: Some("fra".to_owned()),
                detail: "LoadLibraryExW failed: onnxruntime.dll (126)".to_owned(),
            }
        } else {
            ModelStatus::Downloading {
                model_id: "fra".to_owned(),
                received: 4_200_000,
                total: 10_600_000,
            }
        });
        detection.last = entries
            .iter()
            .find(|e| e.creator == "EagerFace")
            .map(|e| LastDetection {
                key: format!("{}/{}", e.realm, e.base),
                path: Some(e.path.clone()),
                fallback_creator: Some("EagerFace".to_owned()),
                at: now_ms() - 95_000,
            });
    }
    let lobby_joined = scenarios.iter().any(|s| s == "lobby");
    let mut map_hotkeys = MapHotkeys::new();
    if let Some(e) = entries.get(3) {
        map_hotkeys.insert(
            "Ctrl+1".to_owned(),
            MapHotkey {
                id: "hk-0".to_owned(),
                map_key: e.key(),
            },
        );
    }
    map_hotkeys.insert(
        "Alt+F2".to_owned(),
        MapHotkey {
            id: "hk-1".to_owned(),
            map_key: "Hens333/Gone/Missing Map.png".to_owned(),
        },
    );
    let last_sync = Some(if scenarios.iter().any(|s| s == "offline" || s == "empty") {
        SyncSummary::Failed {
            offline: true,
            detail: "error sending request: dns error".to_owned(),
            at: now_ms() - 30_000,
        }
    } else {
        SyncSummary::Ok {
            downloaded: 3,
            failed: 0,
            deleted: 0,
            at: now_ms() - 40_000,
        }
    });
    let first = entries.first().cloned();
    Backend {
        startup: StartupState::Starting,
        settings,
        load_error: scenarios.iter().any(|s| s == "loaderror").then(|| {
            "EACCES: permission denied, scandir 'C:\\Users\\demo\\AppData\\Roaming\\dbd-map-overlay\\photo'".to_owned()
        }),
        custom_version: 1,
        last_sync,
        player: PlayerState {
            showing: first.clone().map(|entry| Showing::Map {
                entry,
                origin: PickOrigin::User,
            }),
            can_show_again: first.is_some(),
            preview: false,
            positioning: false,
            awaiting_game: false,
        },
        last_shown: first,
        entries,
        detection,
        lobby: LobbyView {
            joined: lobby_joined,
            code: lobby_joined.then(|| "48213907".to_owned()),
            owner: lobby_joined,
            open: true,
            busy: None,
            health: if lobby_joined {
                LobbyHealth::Ok
            } else {
                LobbyHealth::Unknown
            },
            last_poll: lobby_joined.then(|| now_ms() - 7000),
        },
        map_hotkeys,
        next_id: 2,
        suspended: false,
        update: if scenarios.iter().any(|s| s == "update") {
            UpdateStatus::Ready {
                version: "0.2.0".to_owned(),
            }
        } else {
            UpdateStatus::UpToDate
        },
        images,
        listeners: HashMap::new(),
        scenarios,
    }
}

fn with<R>(f: impl FnOnce(&mut Backend) -> R) -> R {
    BACKEND.with(|b| f(b.borrow_mut().get_or_insert_with(new_backend)))
}

fn to_value(v: impl Serialize) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn emit(name: &'static str, payload: impl Serialize) {
    let payload = to_value(payload);
    let handlers = with(|b| b.listeners.get(name).cloned().unwrap_or_default());
    for handler in handlers {
        handler(payload.clone());
    }
}

fn later(ms: u64, f: impl FnOnce() + 'static) {
    set_timeout(f, Duration::from_millis(ms));
}

async fn sleep(ms: u64) {
    let (tx, rx) = futures_channel();
    later(ms, move || tx.send());
    rx.await;
}

/// Minimal one-shot channel on a JS promise, to avoid a futures dependency.
fn futures_channel() -> (Sender, impl Future<Output = ()>) {
    let mut resolve = None;
    let promise = js_sys::Promise::new(&mut |res, _| resolve = Some(res));
    let future = wasm_bindgen_futures::JsFuture::from(promise);
    (Sender(resolve), async move {
        let _ = future.await;
    })
}

struct Sender(Option<js_sys::Function>);

impl Sender {
    fn send(self) {
        if let Some(resolve) = self.0 {
            let _ = resolve.call0(&wasm_bindgen::JsValue::NULL);
        }
    }
}

pub fn listen(name: &'static str, handler: Box<dyn Fn(Value)>) {
    with(|b| b.listeners.entry(name).or_default().push(std::rc::Rc::from(handler)));
}

pub fn image_url(key: &str) -> String {
    let key = key.trim_start_matches('/');
    with(|b| {
        b.images
            .get(key)
            .or_else(|| b.images.get(&format!("/{key}")))
            .cloned()
            .unwrap_or_default()
    })
}

fn args<T: DeserializeOwned>(args: Option<Value>) -> Result<T, CommandError> {
    serde_json::from_value(args.unwrap_or(Value::Null)).map_err(|e| CommandError::invalid(e.to_string()))
}

fn library(b: &Backend) -> Library {
    let mut entries: Vec<MapEntry> = b
        .entries
        .iter()
        .filter(|e| e.source == MapSource::Custom)
        .cloned()
        .collect();
    entries.extend(b.entries.iter().filter(|e| e.source == MapSource::Photo).cloned());
    Library {
        entries,
        custom_version: b.custom_version,
        load_error: b.load_error.clone(),
        last_sync: b.last_sync.clone(),
    }
}

fn catalog(b: &Backend) -> Catalog {
    let paths = |source| {
        b.entries
            .iter()
            .filter(move |e| e.source == source)
            .map(|e| e.path.clone())
            .collect::<Vec<_>>()
    };
    Catalog::new(paths(MapSource::Custom), paths(MapSource::Photo))
}

fn hotkeys_view(b: &Backend) -> HotkeysView {
    let catalog = catalog(b);
    let detect_inactive = b.settings.detection_mode != dbd_core::settings::DetectionMode::Keybind;
    HotkeysView {
        system: SystemAction::ALL
            .into_iter()
            .map(|action| SystemHotkeyView {
                action,
                accelerator: b.settings.accelerator(action).to_owned(),
                default_accelerator: action.default_accelerator().to_owned(),
                issue: (action == SystemAction::DetectMap && detect_inactive).then_some(HotkeyIssue::Inactive),
            })
            .collect(),
        maps: b
            .map_hotkeys
            .iter()
            .map(|(accelerator, hk)| MapHotkeyView {
                id: hk.id.clone(),
                accelerator: accelerator.clone(),
                map_key: hk.map_key.clone(),
                issue: (catalog.entry_by_key(&hk.map_key).is_none() && accelerator.starts_with("Alt"))
                    .then_some(HotkeyIssue::Unavailable),
            })
            .collect(),
        suspended: b.suspended,
    }
}

fn set_player(f: impl FnOnce(&mut Backend)) {
    let player = with(|b| {
        f(b);
        b.player.clone()
    });
    emit(event::PLAYER, player);
}

fn set_lobby(f: impl FnOnce(&mut LobbyView)) {
    let lobby = with(|b| {
        f(&mut b.lobby);
        b.lobby.clone()
    });
    emit(event::LOBBY, lobby);
}

fn set_detection(f: impl FnOnce(&mut Backend)) {
    let (detection, settings) = with(|b| {
        f(b);
        b.detection.enabled = b.settings.map_detection;
        b.detection.mode = b.settings.detection_mode;
        b.detection.language = b.settings.ocr_language.clone();
        (b.detection.clone(), b.settings.clone())
    });
    emit(event::DETECTION, detection);
    emit(event::SETTINGS, settings);
}

fn run_startup() {
    let hold = with(|b| has(b, "startup"));
    let steps: Vec<StartupState> = {
        let mut s = vec![StartupState::CheckingCatalog];
        for done in [1, 2, 3] {
            s.push(StartupState::Downloading {
                name: format!("Hens333/Ormond/Mount Ormond Resort {done}.png"),
                done,
                total: 3,
            });
        }
        s.push(StartupState::LoadingMaps);
        for done in [0, 10, 20, 30, 40] {
            s.push(StartupState::Thumbnails { done, total: 40 });
        }
        s.push(StartupState::Ready);
        s
    };
    let steps = if hold {
        vec![
            StartupState::CheckingCatalog,
            StartupState::Downloading {
                name: "EagerFace/Haddonfield/Lampkin Lane.jpg".to_owned(),
                done: 12,
                total: 31,
            },
        ]
    } else {
        steps
    };
    for (i, step) in steps.into_iter().enumerate() {
        later(120 * (i as u64 + 1), move || {
            with(|b| b.startup = step.clone());
            emit(event::STARTUP, step);
        });
    }
    if with(|b| has(b, "notices")) {
        later(2500, || {
            let path = with(|b| b.entries.get(5).map(|e| e.path.clone())).unwrap_or_default();
            emit(
                event::NOTICE,
                Notice::MapDetected {
                    path,
                    fallback_creator: Some("EagerFace".to_owned()),
                },
            );
        });
        later(2700, || emit(event::NOTICE, Notice::SyncFailed { offline: true }));
    }
}

#[expect(clippy::too_many_lines, reason = "one arm per command of the contract")]
fn handle(command: &str, raw_args: Option<Value>) -> Result<Value, CommandError> {
    let unit = Ok(Value::Null);
    match command {
        cmd::APP_INFO => Ok(to_value(AppInfo {
            version: "0.1.0".to_owned(),
            platform: Platform::Windows,
            wayland: false,
            image_origin: "mock".to_owned(),
        })),
        cmd::GET_DISPLAYS => Ok(to_value(vec![
            DisplayInfo {
                index: 0,
                name: None,
                width: 2560,
                height: 1440,
                scale_factor: 1.0,
            },
            DisplayInfo {
                index: 1,
                name: Some("DELL U2419H".to_owned()),
                width: 1920,
                height: 1080,
                scale_factor: 1.0,
            },
        ])),
        cmd::STARTUP_STATE => {
            let state = with(|b| b.startup.clone());
            if state == StartupState::Starting {
                run_startup();
            }
            Ok(to_value(state))
        }
        cmd::OPEN_EXTERNAL => {
            let a: dbd_core::ipc::OpenExternalArgs = args(raw_args)?;
            if !a.url.starts_with("http") {
                return Err(CommandError::invalid("http(s) only"));
            }
            if let Some(w) = web_sys::window() {
                let _ = w.open_with_url_and_target(&a.url, "_blank");
            }
            unit
        }
        cmd::SAVE_DEBUG_LOG => {
            let _: dbd_core::ipc::SaveDebugLogArgs = args(raw_args)?;
            Ok(Value::String(
                "C:\\Users\\demo\\Downloads\\dbd-map-overlay-debug.log".to_owned(),
            ))
        }
        cmd::GET_SETTINGS => Ok(with(|b| to_value(&b.settings))),
        cmd::SET_SETTING => {
            let change: SettingChange = args(raw_args)?;
            let settings = with(|b| {
                b.settings
                    .apply(change.clone())
                    .map_err(|e| CommandError::InvalidSetting { key: e.key })?;
                Ok::<_, CommandError>(b.settings.clone())
            })?;
            if matches!(
                change,
                SettingChange::OcrLanguage(_) | SettingChange::DetectionMode(_) | SettingChange::MapDetection(_)
            ) {
                set_detection(|_| {});
                emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            } else {
                emit(event::SETTINGS, &settings);
            }
            Ok(to_value(settings))
        }
        cmd::GET_LIBRARY => Ok(with(|b| to_value(library(b)))),
        cmd::SYNC_MAPS => {
            later(1400, || {
                let library = with(|b| {
                    b.last_sync = Some(if has(b, "offline") {
                        SyncSummary::Failed {
                            offline: true,
                            detail: "offline".to_owned(),
                            at: now_ms(),
                        }
                    } else {
                        SyncSummary::Ok {
                            downloaded: 0,
                            failed: 0,
                            deleted: 0,
                            at: now_ms(),
                        }
                    });
                    library(b)
                });
                emit(event::LIBRARY, library);
            });
            unit
        }
        cmd::DELETE_CUSTOM_MAP => {
            let a: DeleteCustomMapArgs = args(raw_args)?;
            let library = with(|b| {
                let before = b.entries.len();
                b.entries
                    .retain(|e| !(e.source == MapSource::Custom && e.path == a.path));
                if b.entries.len() == before {
                    return Err(CommandError::NotFound);
                }
                b.custom_version += 1;
                Ok(library(b))
            })?;
            emit(event::LIBRARY, library);
            unit
        }
        cmd::PLAYER_STATE => Ok(with(|b| to_value(&b.player))),
        cmd::SHOW_MAP => {
            let a: ShowMapArgs = args(raw_args)?;
            let entry = with(|b| b.entries.iter().find(|e| e.path == a.path).cloned()).ok_or(CommandError::NotFound)?;
            set_player(|b| {
                b.last_shown = Some(entry.clone());
                b.player.showing = Some(Showing::Map {
                    entry,
                    origin: PickOrigin::User,
                });
                b.player.can_show_again = true;
            });
            unit
        }
        cmd::TOGGLE_MAP => {
            let a: ToggleArgs = args(raw_args)?;
            set_player(|b| {
                b.player.showing = if a.on {
                    b.last_shown.clone().map(|entry| Showing::Map {
                        entry,
                        origin: PickOrigin::User,
                    })
                } else {
                    None
                };
            });
            unit
        }
        cmd::SET_PREVIEW => {
            let a: ToggleArgs = args(raw_args)?;
            set_player(|b| b.player.preview = a.on);
            unit
        }
        cmd::SET_POSITIONING => {
            let a: ToggleArgs = args(raw_args)?;
            set_player(|b| b.player.positioning = a.on);
            unit
        }
        cmd::SET_GALLERY_CREATOR => {
            let a: GalleryCreatorArgs = args(raw_args)?;
            set_player(|b| {
                let Some(current) = b.last_shown.clone() else { return };
                if a.creator.is_empty() {
                    return;
                }
                let key = logical_map_key_from_path(&current.path).unwrap_or_default();
                if let Some(entry) = catalog(b)
                    .find_closest(&key, &a.creator, CreatorFallback::Forbidden)
                    .cloned()
                {
                    b.last_shown = Some(entry.clone());
                    if let Some(Showing::Map { origin, .. }) = b.player.showing.clone() {
                        b.player.showing = Some(Showing::Map { entry, origin });
                    }
                }
            });
            unit
        }
        cmd::DETECTION_STATE => Ok(with(|b| to_value(&b.detection))),
        cmd::SET_DETECTION_ENABLED => {
            let a: ToggleArgs = args(raw_args)?;
            if a.on && with(|b| b.settings.ocr_language == OCR_LANGUAGE_ALL) {
                return Err(CommandError::LanguageRequired);
            }
            set_detection(|b| {
                b.settings.map_detection = a.on;
                b.detection.running = a.on;
                b.detection.model = a.on.then(|| ModelStatus::Downloading {
                    model_id: b.settings.ocr_language.clone(),
                    received: 0,
                    total: 10_600_000,
                });
            });
            if a.on {
                for step in 1..=5u64 {
                    later(400 * step, move || {
                        set_detection(|b| {
                            if b.settings.map_detection {
                                b.detection.model = Some(if step == 5 {
                                    ModelStatus::Ready
                                } else {
                                    ModelStatus::Downloading {
                                        model_id: b.settings.ocr_language.clone(),
                                        received: step * 2_650_000,
                                        total: 10_600_000,
                                    }
                                });
                            }
                        });
                    });
                }
            }
            unit
        }
        cmd::LOBBY_STATE => Ok(with(|b| to_value(&b.lobby))),
        cmd::LOBBY_CREATE | cmd::LOBBY_JOIN | cmd::LOBBY_SET_OPEN | cmd::LOBBY_LEAVE | cmd::LOBBY_REFRESH => {
            lobby_command(command, raw_args)
        }
        cmd::HOTKEYS_STATE => Ok(with(|b| to_value(hotkeys_view(b)))),
        cmd::SAVE_MAP_HOTKEY => {
            let a: SaveMapHotkeyArgs = args(raw_args)?;
            with(|b| {
                check_map_hotkey(&b.settings, &a.accelerator)
                    .map_err(|conflict| CommandError::HotkeyConflict { conflict })?;
                let canonical = dbd_core::hotkeys::canonical_accelerator(&a.accelerator);
                if b.map_hotkeys
                    .keys()
                    .any(|k| dbd_core::hotkeys::canonical_accelerator(k) == canonical)
                {
                    return Err(CommandError::HotkeyConflict {
                        conflict: HotkeyConflict::MapHotkey {
                            display: accelerator_to_display(&a.accelerator),
                        },
                    });
                }
                let id = format!("hk-{}", b.next_id);
                b.next_id += 1;
                b.map_hotkeys
                    .insert(a.accelerator.replace(' ', ""), MapHotkey { id, map_key: a.map_key });
                Ok(())
            })?;
            emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            unit
        }
        cmd::DELETE_MAP_HOTKEY => {
            let a: DeleteMapHotkeyArgs = args(raw_args)?;
            with(|b| b.map_hotkeys.retain(|_, hk| hk.id != a.id));
            emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            unit
        }
        cmd::SAVE_SYSTEM_HOTKEY => {
            let a: SaveSystemHotkeyArgs = args(raw_args)?;
            with(|b| {
                check_system_hotkey(&b.settings, &b.map_hotkeys, a.action, &a.accelerator)
                    .map_err(|conflict| CommandError::HotkeyConflict { conflict })?;
                b.settings.set_accelerator(a.action, a.accelerator);
                Ok::<_, CommandError>(())
            })?;
            emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            emit(event::SETTINGS, with(|b| b.settings.clone()));
            unit
        }
        cmd::RESET_SYSTEM_HOTKEY => {
            let a: ResetSystemHotkeyArgs = args(raw_args)?;
            with(|b| {
                b.settings
                    .set_accelerator(a.action, a.action.default_accelerator().to_owned());
            });
            emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            unit
        }
        cmd::SUSPEND_HOTKEYS => {
            let a: ToggleArgs = args(raw_args)?;
            with(|b| b.suspended = a.on);
            emit(event::HOTKEYS, with(|b| hotkeys_view(b)));
            unit
        }
        cmd::GET_DOC => {
            let a: GetDocArgs = args(raw_args)?;
            if with(|b| has(b, "offline")) {
                return Err(CommandError::Network {
                    detail: "offline".to_owned(),
                });
            }
            Ok(Value::String(docs::page(a.page).to_owned()))
        }
        cmd::PICK_DIRECTORY => Ok(Value::String("/home/demo/StreamController/pages".to_owned())),
        cmd::CREATE_STREAMDECK => {
            let a: StreamDeckArgs = args(raw_args)?;
            if a.creator.is_empty() {
                return Err(CommandError::invalid("creator"));
            }
            Ok(to_value(StreamDeckResult {
                pages: 14,
                dir: a
                    .output_dir
                    .unwrap_or_else(|| "~/.var/app/com.core447.StreamController/data/pages".to_owned()),
            }))
        }
        cmd::UPDATE_STATE => Ok(with(|b| to_value(&b.update))),
        cmd::OPEN_OBS | cmd::INSTALL_UPDATE => unit,
        other => Err(CommandError::Internal {
            detail: format!("command {other} not found"),
        }),
    }
}

fn lobby_command(command: &str, raw_args: Option<Value>) -> Result<Value, CommandError> {
    let op = match command {
        cmd::LOBBY_CREATE => LobbyOp::Create,
        cmd::LOBBY_JOIN => LobbyOp::Join,
        cmd::LOBBY_SET_OPEN => LobbyOp::SetOpen,
        cmd::LOBBY_LEAVE => LobbyOp::Leave,
        _ => LobbyOp::Refresh,
    };
    match op {
        LobbyOp::Join => {
            let a: LobbyJoinArgs = args(raw_args)?;
            if a.code.is_empty() || !a.code.chars().all(|c| c.is_ascii_digit()) {
                return Err(CommandError::invalid("code"));
            }
            if a.code.starts_with('0') {
                return Err(CommandError::LobbyRejected);
            }
            set_lobby(|l| {
                l.joined = true;
                l.owner = false;
                l.code = Some(a.code);
                l.health = LobbyHealth::Ok;
                l.last_poll = Some(now_ms());
            });
        }
        LobbyOp::Create => set_lobby(|l| {
            l.joined = true;
            l.owner = true;
            l.open = true;
            l.code = Some("48213907".to_owned());
            l.health = LobbyHealth::Ok;
            l.last_poll = Some(now_ms());
        }),
        LobbyOp::SetOpen => {
            let a: ToggleArgs = args(raw_args)?;
            set_lobby(|l| l.open = a.on);
        }
        LobbyOp::Leave => set_lobby(|l| {
            *l = LobbyView {
                joined: false,
                code: None,
                owner: false,
                open: true,
                busy: None,
                health: LobbyHealth::Unknown,
                last_poll: None,
            };
        }),
        LobbyOp::Refresh => set_lobby(|l| l.last_poll = Some(now_ms())),
    }
    Ok(Value::Null)
}

pub async fn call(command: &str, raw_args: Option<Value>) -> Result<Value, CommandError> {
    let lobby_op = matches!(
        command,
        cmd::LOBBY_CREATE | cmd::LOBBY_JOIN | cmd::LOBBY_SET_OPEN | cmd::LOBBY_LEAVE | cmd::LOBBY_REFRESH
    );
    if lobby_op {
        set_lobby(|l| l.busy = Some(LobbyOp::Refresh));
        sleep(500).await;
        set_lobby(|l| l.busy = None);
    } else {
        sleep(30).await;
    }
    handle(command, raw_args)
}

pub async fn call_raw(command: &str, body: &[u8], headers: &[(&str, String)]) -> Result<Value, CommandError> {
    sleep(300).await;
    if command != cmd::ADD_CUSTOM_MAP {
        return Err(CommandError::internal("unknown raw command"));
    }
    if body.len() > dbd_core::ipc::MAX_CUSTOM_IMAGE_BYTES {
        return Err(CommandError::TooLarge);
    }
    let is_image = body.starts_with(&[0x89, b'P', b'N', b'G'])
        || body.starts_with(&[0xff, 0xd8])
        || (body.len() > 12 && &body[8..12] == b"WEBP");
    if !is_image {
        return Err(CommandError::NotAnImage);
    }
    let name = headers
        .iter()
        .find(|(k, _)| *k == dbd_core::ipc::CUSTOM_NAME_HEADER)
        .and_then(|(_, v)| js_sys::decode_uri_component(v).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let name = crate::format::safe_map_name(&name);
    if name.is_empty() {
        return Err(CommandError::invalid("name"));
    }
    let path = format!("/{name}.png");
    let url = blob_url(body, "image/png");
    let (entry, library) = with(|b| {
        b.entries.retain(|e| !(e.source == MapSource::Custom && e.path == path));
        let parsed = dbd_core::parse_map_path(&path).expect("custom path");
        let entry = MapEntry {
            path: path.clone(),
            source: MapSource::Custom,
            creator: parsed.creator,
            realm: parsed.realm,
            map: parsed.map,
            base: parsed.base,
        };
        b.images.insert(thumb_key(&entry), url.clone());
        b.images.insert(path.clone(), url);
        b.entries.insert(0, entry.clone());
        b.custom_version += 1;
        (entry, library(b))
    });
    emit(event::LIBRARY, library);
    Ok(to_value(entry))
}
