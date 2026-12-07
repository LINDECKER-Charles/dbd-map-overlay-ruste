//! Shared lobby: membership, sharing local picks and applying the other
//! members' picks. Every operation and poll runs under one async lock, so a
//! poll never interleaves with a join or a leave.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dbd_core::ipc::{CommandError, LobbyHealth, LobbyOp, LobbyView};
use dbd_services::lobby::{Lobby, LobbyAction, LobbyApi, LobbyError, LobbySession, MAX_MAP_PAYLOAD, MapShare};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};

const MAX_CODE_DIGITS: usize = 18;
const CUSTOM_CACHE_DIR: &str = "lobby";

/// A change requested by another member, to apply locally.
#[derive(Debug, Clone, PartialEq)]
pub enum Remote {
    Rotation(f64),
    Hide,
    /// Server path of a synced map (untrusted: resolve against the catalogue).
    Standard(String),
    /// A member's own image, saved under the cache folder.
    Custom {
        cache_key: String,
    },
}

#[derive(Debug)]
struct Joined {
    lobby: Lobby,
    owner: bool,
    open: bool,
}

#[derive(Debug, Default)]
struct State {
    joined: Option<Joined>,
    session: LobbySession,
}

#[derive(Debug)]
pub struct LobbyService {
    api: LobbyApi,
    cache: PathBuf,
    state: tokio::sync::Mutex<State>,
    tx: watch::Sender<LobbyView>,
    /// Wakes the poller early (hotkey, refresh button, after a join).
    poke: Notify,
    health: Mutex<LobbyHealth>,
}

impl LobbyService {
    pub fn new(api: LobbyApi, cache: PathBuf) -> Self {
        Self {
            api,
            cache,
            state: tokio::sync::Mutex::new(State::default()),
            tx: watch::channel(LobbyView {
                joined: false,
                code: None,
                owner: false,
                open: false,
                busy: None,
                health: LobbyHealth::Unknown,
                last_poll: None,
            })
            .0,
            poke: Notify::new(),
            health: Mutex::new(LobbyHealth::Unknown),
        }
    }

    pub fn snapshot(&self) -> LobbyView {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<LobbyView> {
        self.tx.subscribe()
    }

    pub fn poke(&self) {
        self.poke.notify_one();
    }

    pub async fn poked(&self) {
        self.poke.notified().await;
    }

    pub async fn create(&self) -> Result<(), CommandError> {
        let mut state = self.begin(LobbyOp::Create).await;
        let result = self.api.create().await;
        self.finish_join(&mut state, result, true)
    }

    pub async fn join(&self, code: &str) -> Result<(), CommandError> {
        let code = code.trim();
        if code.is_empty() || code.len() > MAX_CODE_DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CommandError::invalid("code"));
        }
        let code: u64 = code.parse().map_err(|_| CommandError::invalid("code"))?;
        let mut state = self.begin(LobbyOp::Join).await;
        let result = self.api.join(code).await;
        self.finish_join(&mut state, result, false)
    }

    pub async fn set_open(&self, open: bool) -> Result<(), CommandError> {
        let mut state = self.begin(LobbyOp::SetOpen).await;
        let result = match state.joined.as_ref() {
            Some(j) if j.owner => self.api.set_open(&j.lobby.id, open).await.map_err(|e| to_command(&e)),
            Some(_) => Err(CommandError::LobbyRejected),
            None => Err(CommandError::NotInLobby),
        };
        if result.is_ok()
            && let Some(j) = state.joined.as_mut()
        {
            j.open = open;
        }
        self.publish(&state, None);
        result
    }

    /// Leaves locally even when the server cannot be told.
    pub async fn leave(&self) -> Result<(), CommandError> {
        let mut state = self.begin(LobbyOp::Leave).await;
        let Some(joined) = state.joined.take() else {
            self.publish(&state, None);
            return Err(CommandError::NotInLobby);
        };
        if let Err(e) = self.api.leave(&joined.lobby.id).await {
            tracing::warn!(error = %e, "lobby: leave not acknowledged, leaving locally");
        }
        state.session.reset();
        self.publish(&state, None);
        Ok(())
    }

    /// Sends a local pick to the other members.
    pub async fn share(&self, share: MapShare, rotation: f64) {
        let mut state = self.state.lock().await;
        let Some(joined) = state.joined.as_ref() else { return };
        match self.api.set_map(&joined.lobby.id, &share, rotation).await {
            Ok(()) => state.session.note_local_share(&share, rotation),
            Err(e) => tracing::warn!(error = %e, ?share, "lobby: cannot share the map"),
        }
    }

    /// One poll. `Err` only for a failed request; the caller reports health.
    pub async fn poll(&self) -> Result<Vec<Remote>, LobbyError> {
        let mut state = self.state.lock().await;
        let Some(id) = state.joined.as_ref().map(|j| j.lobby.id.clone()) else {
            return Ok(Vec::new());
        };
        let polled = self.api.get(&id).await;
        let lobby_state = match polled {
            Ok(s) => s,
            Err(e) => {
                self.set_health(LobbyHealth::Unreachable);
                self.publish(&state, None);
                return Err(e);
            }
        };
        let mut remote = Vec::new();
        for action in state.session.on_state(&lobby_state) {
            match action {
                LobbyAction::SetRotation(r) => remote.push(Remote::Rotation(r)),
                LobbyAction::HideMap => remote.push(Remote::Hide),
                LobbyAction::ShowStandard { server_path } => remote.push(Remote::Standard(server_path)),
                LobbyAction::FetchCustom => {
                    let image = self.api.custom_image(&id).await.ok();
                    if let Some(LobbyAction::ShowCustom(b64)) = state.session.on_custom_image(image) {
                        match self.store_custom(&b64).await {
                            Ok(cache_key) => remote.push(Remote::Custom { cache_key }),
                            Err(e) => tracing::warn!(error = %e, "lobby: unusable custom map"),
                        }
                    }
                }
                LobbyAction::ShowCustom(_) => {}
            }
        }
        self.set_health(LobbyHealth::Ok);
        self.tx.send_modify(|v| v.last_poll = Some(crate::now_ms()));
        self.publish(&state, None);
        Ok(remote)
    }

    pub fn is_joined(&self) -> bool {
        self.tx.borrow().joined
    }

    /// Previous health, so the caller can tell a transition.
    fn set_health(&self, health: LobbyHealth) -> LobbyHealth {
        std::mem::replace(
            &mut *self.health.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            health,
        )
    }

    pub fn health(&self) -> LobbyHealth {
        *self.health.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn begin(&self, op: LobbyOp) -> tokio::sync::MutexGuard<'_, State> {
        self.tx.send_modify(|v| v.busy = Some(op));
        let state = self.state.lock().await;
        self.publish(&state, Some(op));
        state
    }

    fn finish_join(
        &self,
        state: &mut State,
        result: Result<Lobby, LobbyError>,
        owner: bool,
    ) -> Result<(), CommandError> {
        let result = result.map(|lobby| {
            tracing::info!(owner, "lobby: joined");
            state.session.reset();
            state.joined = Some(Joined {
                lobby,
                owner,
                open: true,
            });
        });
        if result.is_ok() {
            self.set_health(LobbyHealth::Ok);
            self.poke();
        }
        self.publish(state, None);
        result.map_err(|e| to_command(&e))
    }

    fn publish(&self, state: &State, busy: Option<LobbyOp>) {
        let health = if state.joined.is_some() {
            self.health()
        } else {
            LobbyHealth::Unknown
        };
        self.tx.send_if_modified(|v| {
            let next = LobbyView {
                joined: state.joined.is_some(),
                code: state.joined.as_ref().map(|j| j.lobby.code.clone()),
                owner: state.joined.as_ref().is_some_and(|j| j.owner),
                open: state.joined.as_ref().is_some_and(|j| j.open),
                busy,
                health,
                last_poll: if state.joined.is_some() { v.last_poll } else { None },
            };
            let changed = *v != next;
            *v = next;
            changed
        });
    }

    /// Decodes and keeps a member's custom image; returns its cache key.
    async fn store_custom(&self, b64: &str) -> anyhow::Result<String> {
        anyhow::ensure!(b64.len() <= MAX_MAP_PAYLOAD, "custom map too large");
        let bytes = STANDARD.decode(b64.trim())?;
        let extension = match image::guess_format(&bytes)? {
            image::ImageFormat::Png => "png",
            image::ImageFormat::Jpeg => "jpg",
            image::ImageFormat::WebP => "webp",
            image::ImageFormat::Gif => "gif",
            other => anyhow::bail!("unsupported custom map format {other:?}"),
        };
        let digest = Sha256::digest(&bytes);
        let name = digest.iter().take(12).fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        });
        let key = format!("{CUSTOM_CACHE_DIR}/{name}.{extension}");
        let file = dbd_services::fs::safe_join(&self.cache, &key)?;
        if !file.exists() {
            prune(&self.cache.join(CUSTOM_CACHE_DIR)).await;
            dbd_services::fs::write_atomic(&file, &bytes).await?;
        }
        Ok(key)
    }
}

/// Keeps the lobby image cache small: members' images are only shown once.
async fn prune(dir: &Path) {
    let Ok(mut read) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = read.next_entry().await {
        let _ = tokio::fs::remove_file(entry.path()).await;
    }
}

fn to_command(e: &LobbyError) -> CommandError {
    match e {
        LobbyError::Rejected => CommandError::LobbyRejected,
        LobbyError::InvalidInput(what) => CommandError::invalid(*what),
        LobbyError::Network(_) | LobbyError::Http(_) | LobbyError::InvalidResponse(_) => {
            CommandError::Network { detail: e.to_string() }
        }
    }
}

#[cfg(test)]
mod tests {
    use dbd_services::lobby::Identity;

    use super::*;

    fn service(cache: &Path) -> LobbyService {
        let api = LobbyApi::new(
            reqwest::Client::new(),
            "http://127.0.0.1:9",
            Identity::default(),
            |_| {},
        );
        LobbyService::new(api, cache.to_path_buf())
    }

    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn member_images_are_validated_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let lobby = service(dir.path());
        let first = lobby.store_custom(&STANDARD.encode(png())).await.unwrap();
        assert!(first.starts_with("lobby/"), "{first}");
        assert_eq!(Path::new(&first).extension().and_then(|e| e.to_str()), Some("png"));
        assert_eq!(std::fs::read(dir.path().join(&first)).unwrap(), png());
        assert_eq!(lobby.store_custom(&STANDARD.encode(png())).await.unwrap(), first);

        assert!(lobby.store_custom("not base64 !").await.is_err());
        assert!(lobby.store_custom(&STANDARD.encode(b"plain text")).await.is_err());
    }

    #[tokio::test]
    async fn codes_are_digits_and_operations_need_a_lobby() {
        let dir = tempfile::tempdir().unwrap();
        let lobby = service(dir.path());
        for code in ["", "12a", "-3", &"9".repeat(19)] {
            assert!(
                matches!(lobby.join(code).await, Err(CommandError::InvalidInput { .. })),
                "{code:?}"
            );
        }
        assert_eq!(lobby.leave().await, Err(CommandError::NotInLobby));
        assert_eq!(lobby.set_open(false).await, Err(CommandError::NotInLobby));
        assert!(!lobby.snapshot().joined);
        assert_eq!(lobby.snapshot().busy, None);
        assert_eq!(lobby.poll().await.unwrap(), Vec::new());
    }
}
