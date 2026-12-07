//! The application context: every long-lived service, and the flows that
//! cross them (a pick reaches the overlay, OBS, the lobby and the detector).
//! Commands, hotkeys, the lobby poller and detector events all go through
//! here, so each flow has one implementation.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dbd_core::catalog::{MapEntry, MapSource};
use dbd_core::hotkeys::SystemAction;
use dbd_core::ipc::{
    CommandError, KeybindStatus, LastDetection, Notice, PickOrigin, StartupState, SyncSummary, UpdateStatus, event,
};
use dbd_core::matcher::CreatorFallback;
use dbd_core::settings::{SettingChange, Settings};
use dbd_core::{Catalog, logical_map_key_from_path};
use dbd_detector::DetectorEvent;
use dbd_services::docs::{DOCS_BASE, Docs};
use dbd_services::lobby::{BASE_URL, LobbyApi, MapShare, POLL_INTERVAL};
use dbd_services::photo_sync::{ASSETS_BASE, PhotoSync, SyncError, SyncProgress, SyncReport};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, watch};

use crate::detection::Detection;
use crate::hotkeys::{Binding, Hotkeys};
use crate::library::LibraryStore;
use crate::lobby::{LobbyService, Remote};
use crate::logs::LogBuffer;
use crate::overlay::OverlayHost;
use crate::paths::AppPaths;
use crate::player::{Content, Player, Share, Stage};
use crate::settings_store::SettingsStore;
use crate::{MAIN_LABEL, now_ms};

#[derive(Debug)]
pub struct Ctx {
    pub app: AppHandle,
    pub paths: Arc<AppPaths>,
    pub settings: Arc<SettingsStore>,
    pub library: LibraryStore,
    pub player: Player,
    pub overlay: Arc<OverlayHost>,
    pub hotkeys: Hotkeys,
    pub lobby: LobbyService,
    pub detection: Detection,
    pub sync: PhotoSync,
    pub docs: Docs,
    pub logs: Arc<LogBuffer>,
    pub startup: watch::Sender<StartupState>,
    pub update: watch::Sender<UpdateStatus>,
    /// Folders the user chose with the folder picker (Stream Deck output).
    pub picked_dirs: Mutex<HashSet<PathBuf>>,
    /// Local picks to send to the lobby, in order, without blocking the pick.
    shares: mpsc::UnboundedSender<Share>,
}

/// Queues the app context consumes in its background tasks.
#[derive(Debug)]
pub struct Queues {
    pub detector: mpsc::UnboundedReceiver<DetectorEvent>,
    pub shares: mpsc::UnboundedReceiver<Share>,
}

impl Ctx {
    /// Builds every service. Detector events are delivered on the returned
    /// channel; feed them to [`Ctx::on_detector_event`].
    pub fn new(
        app: AppHandle,
        paths: Arc<AppPaths>,
        overlay: Arc<OverlayHost>,
        logs: Arc<LogBuffer>,
    ) -> anyhow::Result<(Arc<Self>, Queues)> {
        let http = dbd_services::http::client()?;
        let settings = Arc::new(SettingsStore::load(paths.settings_file.clone()));
        let store = Arc::clone(&settings);
        let lobby_api = LobbyApi::new(http.clone(), BASE_URL, settings.identity(), move |identity| {
            store.set_identity(identity);
        });
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (shares_tx, shares_rx) = mpsc::unbounded_channel();
        let ctx = Self {
            library: LibraryStore::new(Arc::clone(&paths)),
            player: Player::default(),
            hotkeys: Hotkeys::load(paths.hotkeys_file.clone()),
            lobby: LobbyService::new(lobby_api, paths.cache.clone()),
            detection: Detection::new(
                paths.ocr_models.clone(),
                paths.photo.clone(),
                settings.subscribe(),
                events_tx,
            ),
            sync: PhotoSync::new(http.clone(), ASSETS_BASE, paths.photo.clone()),
            docs: Docs::new(http, DOCS_BASE),
            startup: watch::channel(StartupState::Starting).0,
            update: watch::channel(UpdateStatus::Idle).0,
            picked_dirs: Mutex::new(HashSet::new()),
            shares: shares_tx,
            app,
            paths,
            settings,
            overlay,
            logs,
        };
        Ok((
            Arc::new(ctx),
            Queues {
                detector: events_rx,
                shares: shares_rx,
            },
        ))
    }

    pub fn stage<'a>(&'a self, settings: &'a Settings) -> Stage<'a> {
        Stage {
            app: &self.app,
            overlay: &self.overlay,
            library: &self.library,
            paths: &self.paths,
            settings,
        }
    }

    pub fn render(&self) {
        let settings = self.settings.get();
        self.player.render(self.stage(&settings));
    }

    pub fn emit<T: Serialize + Clone>(&self, name: &str, payload: T) {
        if let Err(e) = self.app.emit_to(MAIN_LABEL, name, payload) {
            tracing::debug!(name, error = %e, "ctx: cannot emit");
        }
    }

    pub fn notify(&self, notice: Notice) {
        tracing::debug!(?notice, "notice");
        self.emit(event::NOTICE, notice);
    }

    // ------------------------------------------------------------ picks

    /// Puts a map on the overlay and tells the lobby, unless the lobby sent it.
    pub fn pick(&self, entry: MapEntry, origin: PickOrigin, logical_key: Option<String>) {
        if origin != PickOrigin::Detector {
            self.detection.release_overlay();
        }
        let settings = self.settings.get();
        let share = self
            .player
            .show(self.stage(&settings), Content::Map { entry, origin }, logical_key);
        if origin != PickOrigin::Lobby
            && let Some(share) = share
        {
            self.share(share);
        }
    }

    pub fn show_path(&self, path: &str) -> Result<(), CommandError> {
        let entry = self
            .library
            .catalog()
            .entry_by_path(path)
            .cloned()
            .ok_or(CommandError::NotFound)?;
        self.pick(entry, PickOrigin::User, None);
        Ok(())
    }

    /// `show-map=` argument or Stream Deck button: a full key, or anything
    /// the matcher can resolve.
    pub async fn show_external(&self, key: &str) {
        // A button pressed while the app starts waits for the catalogue.
        let mut startup = self.startup.subscribe();
        if startup.wait_for(|s| *s == StartupState::Ready).await.is_err() {
            return;
        }
        let catalog = self.library.catalog();
        if let Some(entry) = resolve_key(&catalog, key, &self.settings.get().preferred_creator) {
            self.pick(entry, PickOrigin::External, None);
        } else {
            tracing::warn!(key, "external: no map matches");
        }
    }

    pub fn hide(&self) {
        self.detection.release_overlay();
        let settings = self.settings.get();
        let share = self.player.hide(self.stage(&settings));
        self.share(share);
    }

    pub fn toggle(&self) {
        let settings = self.settings.get();
        if let Some(share) = self.player.toggle(self.stage(&settings)) {
            if share == Share::Hide {
                self.detection.release_overlay();
            }
            self.share(share);
        }
    }

    pub fn set_toggle(&self, on: bool) {
        let showing = self.player.snapshot().showing.is_some();
        if on != showing {
            self.toggle();
        }
    }

    fn share(&self, share: Share) {
        if self.lobby.is_joined() {
            let _ = self.shares.send(share);
        }
    }

    /// Sends queued picks to the lobby, one at a time and in order.
    pub async fn run_lobby_sharer(self: Arc<Self>, mut shares: mpsc::UnboundedReceiver<Share>) {
        while let Some(share) = shares.recv().await {
            self.send_share(share).await;
        }
    }

    async fn send_share(&self, share: Share) {
        if !self.lobby.is_joined() {
            return;
        }
        let map_share = match share {
            Share::Hide => MapShare::Hide,
            Share::Map(entry) => match entry.source {
                MapSource::Photo => MapShare::Standard(entry.path),
                MapSource::Custom => {
                    let Some(file) = self.library.file_of(&entry) else {
                        return;
                    };
                    match tokio::fs::read(&file).await {
                        Ok(bytes) => MapShare::Custom(bytes),
                        Err(e) => {
                            tracing::warn!(error = %e, "lobby: cannot read the custom map to share");
                            return;
                        }
                    }
                }
            },
        };
        self.lobby.share(map_share, self.settings.get().rotation).await;
    }

    // ------------------------------------------------------------ settings

    pub fn apply_setting(&self, change: SettingChange) -> Result<Settings, CommandError> {
        if let SettingChange::MapDetection(on) = change {
            self.set_detection_enabled(on)?;
            return Ok(self.settings.get());
        }
        let settings = self
            .settings
            .apply(change.clone())
            .map_err(|e| CommandError::InvalidSetting { key: e.key })?;
        if change.affects_overlay() {
            self.player.render(self.stage(&settings));
        }
        match change {
            SettingChange::Rotation(_) => {
                if let Some(share) = self.player.current_share() {
                    self.share(share);
                }
            }
            SettingChange::DetectionMode(_) => {
                self.reload_hotkeys();
                // The detector reads its mode when it starts.
                if settings.map_detection && Detection::can_start(&settings) {
                    self.detection.stop();
                    self.detection.start();
                }
            }
            SettingChange::PreferredCreator(creator) if !creator.is_empty() => {
                self.retarget_creator(&creator);
            }
            SettingChange::UiLanguage(_) => crate::tray::refresh(&self.app, &settings),
            _ => {}
        }
        Ok(settings)
    }

    pub fn retarget_creator(&self, creator: &str) {
        let settings = self.settings.get();
        self.player
            .retarget_creator(self.stage(&settings), &self.library.catalog(), creator);
    }

    pub fn set_detection_enabled(&self, on: bool) -> Result<(), CommandError> {
        if on {
            if !Detection::can_start(&self.settings.get()) {
                return Err(CommandError::LanguageRequired);
            }
            self.settings.update(|s| s.map_detection = true);
            self.detection.start();
        } else {
            self.settings.update(|s| s.map_detection = false);
            self.detection.stop();
        }
        Ok(())
    }

    fn rotate(&self) {
        let next = (self.settings.get().rotation + 90.0).rem_euclid(360.0);
        if let Err(e) = self.apply_setting(SettingChange::Rotation(next)) {
            tracing::warn!(error = %e, "hotkeys: cannot rotate");
        }
    }

    // ------------------------------------------------------------ hotkeys

    /// Re-registers global hotkeys off the main thread.
    pub fn reload_hotkeys(&self) {
        let failed = self.hotkeys.apply(&self.app, &self.settings.get());
        for accelerator in failed {
            self.notify(Notice::HotkeyFailed { accelerator });
        }
    }

    pub fn on_hotkey(&self, binding: Binding) {
        tracing::debug!(?binding, "hotkey pressed");
        match binding {
            Binding::System(SystemAction::CheckLobby) => self.lobby.poke(),
            Binding::System(SystemAction::ToggleMap) => self.toggle(),
            Binding::System(SystemAction::RotateMap) => self.rotate(),
            Binding::System(SystemAction::DetectMap) => self.detection.trigger_keybind(),
            Binding::Map { map_key } => {
                let catalog = self.library.catalog();
                if let Some(entry) = resolve_key(&catalog, &map_key, &self.settings.get().preferred_creator) {
                    self.pick(entry, PickOrigin::User, None);
                } else {
                    tracing::warn!(map_key, "hotkeys: no map matches");
                }
            }
        }
    }

    // ------------------------------------------------------------ detector

    pub fn on_detector_event(&self, event: DetectorEvent) {
        match event {
            DetectorEvent::MapDetected(key) => self.on_map_detected(key),
            DetectorEvent::MatchEnded(reason) => {
                tracing::info!(reason, "detection: match ended");
                let settings = self.settings.get();
                let share = self.player.hide(self.stage(&settings));
                self.share(share);
                self.notify(Notice::MatchEnded);
            }
            DetectorEvent::ModelStatus(status) => self.detection.on_model_status(&status),
            DetectorEvent::KeybindStatus(status) => match self.detection.on_keybind_status(&status) {
                KeybindStatus::Scanning => self.notify(Notice::DetectingNow),
                KeybindStatus::NotFound { reason } => self.notify(Notice::NothingDetected { reason }),
                KeybindStatus::Matched => {}
            },
        }
    }

    fn on_map_detected(&self, key: String) {
        let settings = self.settings.get();
        let preferred = settings.preferred_creator.trim();
        let entry = self
            .library
            .catalog()
            .find_closest(&key, preferred, CreatorFallback::Allowed)
            .cloned();
        let Some(entry) = entry else {
            tracing::info!(key, "detection: no local image");
            self.detection.set_last(LastDetection {
                key: key.clone(),
                path: None,
                fallback_creator: None,
                at: now_ms(),
            });
            self.notify(Notice::DetectedWithoutImage { key });
            return;
        };
        let fallback_creator =
            (!preferred.is_empty() && !entry.creator.eq_ignore_ascii_case(preferred)).then(|| entry.creator.clone());
        if let Some(creator) = &fallback_creator {
            tracing::info!(key, preferred, creator, "detection: preferred creator has no copy");
        }
        self.detection.set_last(LastDetection {
            key: key.clone(),
            path: Some(entry.path.clone()),
            fallback_creator: fallback_creator.clone(),
            at: now_ms(),
        });
        self.notify(Notice::MapDetected {
            path: entry.path.clone(),
            fallback_creator,
        });
        self.pick(entry, PickOrigin::Detector, Some(key));
    }

    // ------------------------------------------------------------ game

    /// Shows the overlay only while the game runs ([`crate::game::watch`]).
    pub async fn follow_game(self: Arc<Self>, mut open: watch::Receiver<bool>) {
        loop {
            let now = *open.borrow_and_update();
            let settings = self.settings.get();
            let stage = self.stage(&settings);
            // Not shared: the lobby's members may still be in the match.
            if !now && self.player.drop_detected(stage) {
                self.detection.release_overlay();
                tracing::info!("game: closed, detected map dropped");
            }
            self.player.set_game_open(stage, now);
            if open.changed().await.is_err() {
                return;
            }
        }
    }

    // ------------------------------------------------------------ lobby

    /// Polls every [`POLL_INTERVAL`], or at once when poked.
    pub async fn run_lobby_poller(self: Arc<Self>) {
        loop {
            tokio::select! {
                () = tokio::time::sleep(POLL_INTERVAL) => {}
                () = self.lobby.poked() => {}
            }
            if !self.lobby.is_joined() || *self.startup.borrow() != StartupState::Ready {
                continue;
            }
            let reachable = self.lobby.health() != dbd_core::ipc::LobbyHealth::Unreachable;
            match self.lobby.poll().await {
                Ok(changes) => {
                    for change in changes {
                        self.apply_remote(change);
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "lobby: poll failed");
                    if reachable {
                        self.notify(Notice::LobbyUnreachable);
                    }
                }
            }
        }
    }

    fn apply_remote(&self, change: Remote) {
        let settings = self.settings.get();
        match change {
            Remote::Rotation(rotation) => {
                let settings = self.settings.update(|s| s.rotation = rotation);
                self.player.render(self.stage(&settings));
            }
            Remote::Hide => {
                self.detection.release_overlay();
                self.player.hide(self.stage(&settings));
            }
            Remote::Standard(server_path) => {
                let catalog = self.library.catalog();
                let entry = catalog
                    .entry_by_path(&server_path)
                    .filter(|e| e.source == MapSource::Photo)
                    .or_else(|| {
                        let key = logical_map_key_from_path(&server_path)?;
                        catalog.find_closest(&key, &settings.preferred_creator, CreatorFallback::Allowed)
                    })
                    .cloned();
                let Some(entry) = entry else {
                    tracing::info!(server_path, "lobby: unknown map");
                    return;
                };
                let already = matches!(
                    self.player.current(),
                    Some(Content::Map { entry: ref current, .. }) if current.path == entry.path
                );
                if !already {
                    self.pick(entry, PickOrigin::Lobby, None);
                }
            }
            Remote::Custom { cache_key } => {
                self.detection.release_overlay();
                self.player
                    .show(self.stage(&settings), Content::LobbyCustom { cache_key }, None);
            }
        }
    }

    // ------------------------------------------------------------ maps

    /// Startup: hotkeys, catalogue sync, maps, thumbnails, then detection.
    pub async fn start(self: Arc<Self>) {
        self.reload_hotkeys();
        Arc::clone(&self).sync_maps(true).await;
        self.startup.send_replace(StartupState::Ready);
        let settings = self.settings.get();
        if settings.map_detection {
            if Detection::can_start(&settings) {
                self.detection.start();
            } else {
                self.settings.update(|s| s.map_detection = false);
            }
        }
        self.render();
    }

    /// Syncs the synced maps, reloads the catalogue and its thumbnails.
    /// `startup` reports progress on the startup state.
    pub async fn sync_maps(self: Arc<Self>, startup: bool) -> SyncSummary {
        let progress = Arc::clone(&self);
        let report = self
            .sync
            .run(move |p| {
                if startup {
                    progress.startup.send_replace(match p {
                        SyncProgress::CheckingCatalog => StartupState::CheckingCatalog,
                        SyncProgress::Updating { name, done, total } => StartupState::Downloading {
                            name,
                            done: u32::try_from(done).unwrap_or(u32::MAX),
                            total: u32::try_from(total).unwrap_or(u32::MAX),
                        },
                        SyncProgress::Finished => StartupState::LoadingMaps,
                    });
                }
            })
            .await;
        let summary = summary(report);
        if let SyncSummary::Failed { offline, detail, .. } = &summary {
            tracing::warn!(offline, detail, "sync: failed, keeping the local maps");
            self.notify(Notice::SyncFailed { offline: *offline });
        }
        self.library.set_last_sync(summary.clone());
        self.detection.reload_realms();
        if startup {
            self.startup.send_replace(StartupState::LoadingMaps);
        }
        self.library
            .refresh(|done, total| {
                if startup {
                    self.startup.send_replace(StartupState::Thumbnails { done, total });
                }
            })
            .await;
        summary
    }

    pub async fn delete_custom(&self, path: &str) -> Result<(), CommandError> {
        let shown = matches!(
            self.player.current(),
            Some(Content::Map { ref entry, .. }) if entry.source == MapSource::Custom && entry.path == path
        );
        self.library.delete_custom(path).await?;
        if shown {
            self.hide();
        }
        Ok(())
    }
}

/// Exact `Creator/Realm/Map` key, else the matcher (any creator).
fn resolve_key(catalog: &Catalog, key: &str, preferred_creator: &str) -> Option<MapEntry> {
    catalog
        .entry_by_key(key)
        .or_else(|| catalog.find_closest(key, preferred_creator, CreatorFallback::Allowed))
        .cloned()
}

fn summary(report: SyncReport) -> SyncSummary {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    match report {
        SyncReport::Ok {
            downloaded,
            failed,
            deleted,
        } => SyncSummary::Ok {
            downloaded: count(downloaded),
            failed: count(failed),
            deleted: count(deleted),
            at: now_ms(),
        },
        SyncReport::Failed { error } => SyncSummary::Failed {
            offline: matches!(error, SyncError::Network(_)),
            detail: error.to_string(),
            at: now_ms(),
        },
    }
}
