//! What the overlay and OBS show, and why. Port of the upstream renderer's
//! `player.js` plus the main process `applyMapChange`, moved to the backend so
//! hotkeys, the lobby and the detector work while the window is in the tray.
//!
//! Every operation runs under one lock, so two picks can never render out of
//! order. Rendering asks Tauri for the monitors, which round-trips through the
//! main thread: never call the player from a main-thread callback (tray,
//! shortcut, window event); spawn a task instead.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use dbd_core::Catalog;
use dbd_core::assets::{ImageKind, image_url};
use dbd_core::catalog::{MapEntry, MapSource};
use dbd_core::ipc::{PickOrigin, PlayerState, Showing};
use dbd_core::matcher::CreatorFallback;
use dbd_core::overlay::Size;
use dbd_core::{Settings, logical_map_key_from_path};
use tokio::sync::watch;

use crate::displays;
use crate::library::LibraryStore;
use crate::overlay::geometry::{compute, select_display};
use crate::overlay::{Frame, OverlayHost};
use crate::paths::AppPaths;

/// What can be on the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Map {
        entry: MapEntry,
        origin: PickOrigin,
    },
    /// A lobby member's own image, saved under the cache folder.
    LobbyCustom {
        cache_key: String,
    },
}

/// What a change means for the lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Share {
    Hide,
    Map(MapEntry),
}

#[derive(Debug, Default)]
struct Core {
    /// `None`: nothing shown.
    current: Option<Content>,
    /// Last thing shown, for "show again".
    cached: Option<Content>,
    /// `Realm/Map` identity of the current map, kept across creator changes.
    logical_key: Option<String>,
    preview: bool,
    positioning: bool,
    /// The game is running.
    game_open: bool,
}

impl Core {
    /// The overlay draws over the game only, except while the user sets it
    /// up (preview, positioning).
    fn overlay_allowed(&self) -> bool {
        self.game_open || self.preview || self.positioning
    }
}

/// Everything rendering needs, borrowed from the app context.
#[derive(Debug, Clone, Copy)]
pub struct Stage<'a> {
    pub app: &'a tauri::AppHandle,
    pub overlay: &'a OverlayHost,
    pub library: &'a LibraryStore,
    pub paths: &'a AppPaths,
    pub settings: &'a Settings,
}

#[derive(Debug)]
pub struct Player {
    core: Mutex<Core>,
    op: Mutex<()>,
    tx: watch::Sender<PlayerState>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            core: Mutex::new(Core::default()),
            op: Mutex::new(()),
            tx: watch::channel(PlayerState::default()).0,
        }
    }
}

impl Player {
    pub fn snapshot(&self) -> PlayerState {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<PlayerState> {
        self.tx.subscribe()
    }

    /// The current map, for the lobby and the debug log.
    pub fn current(&self) -> Option<Content> {
        lock(&self.core).current.clone()
    }

    /// Puts `content` on the overlay. `logical_key` is the `Realm/Map` the
    /// detector read, when it is the source.
    pub fn show(&self, stage: Stage<'_>, content: Content, logical_key: Option<String>) -> Option<Share> {
        let _op = lock(&self.op);
        self.show_locked(stage, content, logical_key)
    }

    fn show_locked(&self, stage: Stage<'_>, content: Content, logical_key: Option<String>) -> Option<Share> {
        let share = {
            let mut core = lock(&self.core);
            core.positioning = false;
            core.logical_key = logical_key.or_else(|| match &content {
                Content::Map { entry, .. } => logical_map_key_from_path(&entry.path),
                Content::LobbyCustom { .. } => None,
            });
            core.cached = Some(content.clone());
            core.current = Some(content.clone());
            match content {
                Content::Map { entry, .. } => Some(Share::Map(entry)),
                Content::LobbyCustom { .. } => None,
            }
        };
        stage.overlay.set_positioning(false);
        self.render_locked(stage);
        share
    }

    /// Empties the overlay; the map stays available to show again.
    pub fn hide(&self, stage: Stage<'_>) -> Share {
        let _op = lock(&self.op);
        self.hide_locked(stage)
    }

    fn hide_locked(&self, stage: Stage<'_>) -> Share {
        {
            let mut core = lock(&self.core);
            core.current = None;
            core.positioning = false;
        }
        self.render_locked(stage);
        Share::Hide
    }

    /// Hides the map, or shows the last one again.
    pub fn toggle(&self, stage: Stage<'_>) -> Option<Share> {
        let _op = lock(&self.op);
        let cached = {
            let core = lock(&self.core);
            if core.current.is_some() {
                None
            } else {
                Some(core.cached.clone())
            }
        };
        match cached {
            None => Some(self.hide_locked(stage)),
            Some(None) => None,
            Some(Some(content)) => {
                let key = lock(&self.core).logical_key.clone();
                self.show_locked(stage, content, key)
            }
        }
    }

    /// The current map as a lobby share (after a rotation, for instance).
    /// `None` for a member's custom image: it is theirs to share, and
    /// upstream never re-sent it.
    pub fn current_share(&self) -> Option<Share> {
        match lock(&self.core).current.clone() {
            Some(Content::Map { entry, .. }) => Some(Share::Map(entry)),
            Some(Content::LobbyCustom { .. }) => None,
            None => Some(Share::Hide),
        }
    }

    pub fn set_preview(&self, stage: Stage<'_>, on: bool) {
        let _op = lock(&self.op);
        let changed = {
            let mut core = lock(&self.core);
            std::mem::replace(&mut core.preview, on) != on
        };
        if changed {
            self.render_locked(stage);
        }
    }

    pub fn set_positioning(&self, stage: Stage<'_>, on: bool) {
        let _op = lock(&self.op);
        lock(&self.core).positioning = on;
        stage.overlay.set_positioning(on);
        // With the game closed, positioning is what shows the map.
        self.render_locked(stage);
    }

    /// Follows the game: the overlay keeps the current map but draws it only
    /// while the game runs.
    pub fn set_game_open(&self, stage: Stage<'_>, open: bool) {
        let _op = lock(&self.op);
        let changed = {
            let mut core = lock(&self.core);
            std::mem::replace(&mut core.game_open, open) != open
        };
        if changed {
            self.render_locked(stage);
        }
    }

    /// Drops a map the detector put up: it belongs to a match, and closing the
    /// game ends it. Returns whether one was dropped.
    pub fn drop_detected(&self, stage: Stage<'_>) -> bool {
        let _op = lock(&self.op);
        let detected = matches!(
            lock(&self.core).current,
            Some(Content::Map {
                origin: PickOrigin::Detector,
                ..
            })
        );
        if detected {
            self.hide_locked(stage);
        }
        detected
    }

    /// Same map, another creator's layout (gallery creator filter, preferred
    /// creator). Never falls back to a third creator: no layout means no change.
    pub fn retarget_creator(&self, stage: Stage<'_>, catalog: &Catalog, creator: &str) {
        let _op = lock(&self.op);
        let (identity, current, cached) = {
            let core = lock(&self.core);
            let path_of = |c: &Option<Content>| match c {
                Some(Content::Map { entry, .. }) => logical_map_key_from_path(&entry.path),
                _ => None,
            };
            (
                core.logical_key
                    .clone()
                    .or_else(|| path_of(&core.current))
                    .or_else(|| path_of(&core.cached)),
                core.current.clone(),
                core.cached.clone(),
            )
        };
        let Some(identity) = identity else { return };
        let Some(target) = catalog
            .find_closest(&identity, creator, CreatorFallback::Forbidden)
            .cloned()
        else {
            tracing::debug!(identity, creator, "player: no layout for this creator");
            return;
        };
        match current {
            None => {
                if let Some(Content::Map { origin, .. }) = cached {
                    lock(&self.core).cached = Some(Content::Map { entry: target, origin });
                    self.publish();
                }
            }
            Some(Content::Map { entry, origin }) if entry.path != target.path => {
                self.show_locked(stage, Content::Map { entry: target, origin }, Some(identity));
            }
            _ => {}
        }
    }

    /// Re-renders after a settings change, a new display or a page reload.
    pub fn render(&self, stage: Stage<'_>) {
        let _op = lock(&self.op);
        self.render_locked(stage);
    }

    fn render_locked(&self, stage: Stage<'_>) {
        let (current, preview, allowed) = {
            let core = lock(&self.core);
            (core.current.clone(), core.preview, core.overlay_allowed())
        };
        let origin = dbd_core::assets::scheme_origin(cfg!(windows));
        let obs_source = current.as_ref().and_then(|c| source_of(stage, c, origin));
        let overlay_source = if preview {
            stage.library.preview_image().map(|file| Source {
                url: image_url(origin, ImageKind::Cache, "preview.png", version(&file)),
                file,
            })
        } else {
            obs_source.clone()
        };

        let s = stage.settings;
        stage.overlay.present_obs(match &obs_source {
            Some(src) => Frame {
                src: Some(src.url.clone()),
                width: s.size,
                ..Frame::default()
            },
            None => Frame::default(),
        });

        let positioning = lock(&self.core).positioning;
        let Some(src) = overlay_source else {
            stage.overlay.present_overlay(
                Frame {
                    positioning,
                    ..Frame::default()
                },
                None,
            );
            self.publish();
            return;
        };
        let Ok((width, height)) = image::image_dimensions(&src.file) else {
            tracing::warn!(file = %src.file.display(), "player: unreadable image, hiding");
            stage.overlay.present_overlay(Frame::default(), None);
            self.publish();
            return;
        };
        let screens = displays::list(stage.app);
        let Some(screen) = select_display(&screens, s.monitor) else {
            tracing::warn!("player: no display");
            self.publish();
            return;
        };
        let geometry = compute(
            s,
            Size { width, height },
            screen,
            screens.len(),
            cfg!(target_os = "linux"),
        );
        stage.overlay.present_overlay(
            Frame {
                src: (allowed && !s.hide_overlay).then_some(src.url),
                width: s.size,
                opacity: Some(s.opacity),
                rotation: s.rotation,
                layout: Some(geometry.layout),
                positioning,
            },
            Some(geometry.bounds),
        );
        self.publish();
    }

    fn publish(&self) {
        let state = {
            let core = lock(&self.core);
            PlayerState {
                showing: core.current.as_ref().map(|c| match c {
                    Content::Map { entry, origin } => Showing::Map {
                        entry: entry.clone(),
                        origin: *origin,
                    },
                    Content::LobbyCustom { .. } => Showing::LobbyCustom,
                }),
                can_show_again: core.current.is_none() && core.cached.is_some(),
                preview: core.preview,
                positioning: core.positioning,
                awaiting_game: core.current.is_some() && !core.overlay_allowed(),
            }
        };
        self.tx.send_if_modified(|old| {
            let changed = *old != state;
            *old = state;
            changed
        });
    }
}

#[derive(Debug, Clone)]
struct Source {
    url: String,
    file: PathBuf,
}

fn source_of(stage: Stage<'_>, content: &Content, origin: &str) -> Option<Source> {
    let (kind, key, file) = match content {
        Content::Map { entry, .. } => (
            match entry.source {
                MapSource::Photo => ImageKind::Photo,
                MapSource::Custom => ImageKind::Custom,
            },
            entry.path.clone(),
            stage.library.file_of(entry)?,
        ),
        Content::LobbyCustom { cache_key } => (
            ImageKind::Cache,
            cache_key.clone(),
            dbd_services::fs::safe_join(&stage.paths.cache, cache_key).ok()?,
        ),
    };
    Some(Source {
        url: image_url(origin, kind, &key, version(&file)),
        file,
    })
}

/// Cache-buster from the file's modification time: a re-synced or
/// re-imported image with the same name is not served stale.
fn version(file: &std::path::Path) -> Option<u64> {
    let modified = std::fs::metadata(file).and_then(|m| m.modified()).ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_draws_over_the_game_or_while_set_up() {
        let mut core = Core::default();
        assert!(!core.overlay_allowed());
        core.game_open = true;
        assert!(core.overlay_allowed());
        core.game_open = false;
        core.preview = true;
        assert!(core.overlay_allowed());
        core.preview = false;
        core.positioning = true;
        assert!(core.overlay_allowed());
    }

    #[test]
    fn a_map_up_with_the_game_closed_awaits_the_game() {
        let player = Player::default();
        player.publish();
        assert!(!player.snapshot().awaiting_game, "nothing to await");

        lock(&player.core).current = Some(Content::LobbyCustom {
            cache_key: "lobby.png".into(),
        });
        player.publish();
        assert!(player.snapshot().awaiting_game);

        lock(&player.core).positioning = true;
        player.publish();
        assert!(!player.snapshot().awaiting_game, "positioning shows it");

        let mut core = lock(&player.core);
        core.positioning = false;
        core.game_open = true;
        drop(core);
        player.publish();
        assert!(!player.snapshot().awaiting_game);
    }
}
