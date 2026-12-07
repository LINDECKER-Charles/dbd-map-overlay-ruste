//! Pure poll state machine reproducing the renderer's `checkUpdate`
//! (`docs/upstream/ui.md` §3). It performs no I/O: the caller feeds it server
//! answers and executes the returned actions.
//!
//! Callers must not run two polls concurrently; overlapping polls are only
//! guarded as far as upstream did (remote map recorded before any await).

use serde_json::Value;

use super::api::{LobbyState, MapKind, MapShare};

/// Side effect the caller must carry out.
#[derive(Debug, Clone, PartialEq)]
pub enum LobbyAction {
    /// Persist the rotation setting (degrees, 0..360).
    SetRotation(f64),
    /// Hide the overlay.
    HideMap,
    /// Show a catalogue map; `server_path` is untrusted and must be resolved
    /// against the local catalogue (never used as a filesystem path directly).
    ShowStandard { server_path: String },
    /// Call `custom_image`, then feed the answer to [`LobbySession::on_custom_image`].
    FetchCustom,
    /// Show this base64 custom image.
    ShowCustom(String),
}

/// Server rotation (number or numeric string) → integer degrees in `0..360`.
/// `None` when it is not a finite number.
pub fn normalize_rotation(value: &Value) -> Option<f64> {
    let num = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() { 0.0 } else { s.parse::<f64>().ok()? }
        }
        _ => return None,
    };
    normalize_degrees(num)
}

fn normalize_degrees(degrees: f64) -> Option<f64> {
    degrees.is_finite().then(|| degrees.round().rem_euclid(360.0))
}

#[derive(Debug)]
struct PendingFetch {
    requested: Option<String>,
    previous: Option<String>,
}

/// Last values applied from the server, so a poll only acts on changes.
#[derive(Debug, Default)]
pub struct LobbySession {
    map: String,
    map_hash: Option<String>,
    rotation: f64,
    pending: Option<PendingFetch>,
}

impl LobbySession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything applied so far (leaving a lobby).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Records a map/rotation this client just sent so the next poll does not re-apply it.
    pub fn note_local_share(&mut self, _share: &MapShare, rotation: f64) {
        if let Some(rotation) = normalize_degrees(rotation) {
            self.rotation = rotation;
        }
    }

    /// `false` when a newer poll replaced `server_path` while the caller was
    /// waiting (catalogue loading): the stale action must be dropped.
    pub fn is_current_standard(&self, server_path: &str) -> bool {
        self.map == server_path
    }

    pub fn on_state(&mut self, state: &LobbyState) -> Vec<LobbyAction> {
        let mut actions = Vec::new();
        if let Some(raw) = &state.rotation {
            match normalize_rotation(raw) {
                None => tracing::debug!("lobby::checkUpdate::invalid-rotation"),
                Some(rotation) if (rotation - self.rotation).abs() > f64::EPSILON => {
                    self.rotation = rotation;
                    actions.push(LobbyAction::SetRotation(rotation));
                }
                Some(_) => {}
            }
        }
        match state.kind {
            MapKind::Standard => self.on_standard(state.map.as_deref(), &mut actions),
            MapKind::Custom => self.on_custom(state, &mut actions),
            MapKind::Other => {}
        }
        actions
    }

    fn on_standard(&mut self, map: Option<&str>, actions: &mut Vec<LobbyAction>) {
        let Some(map) = map else { return };
        if self.map == map {
            return;
        }
        map.clone_into(&mut self.map);
        self.map_hash = None;
        self.pending = None;
        actions.push(if map.is_empty() {
            LobbyAction::HideMap
        } else {
            LobbyAction::ShowStandard {
                server_path: map.to_owned(),
            }
        });
    }

    // Upstream's `lastMapUser === last_changer` guard never fires (the field is
    // never assigned). It is deliberately not reproduced: enabling it would
    // swallow later maps from the same user.
    fn on_custom(&mut self, state: &LobbyState, actions: &mut Vec<LobbyAction>) {
        if self.map_hash == state.map_hash {
            return;
        }
        let previous = std::mem::replace(&mut self.map_hash, state.map_hash.clone());
        self.map.clear();
        self.pending = Some(PendingFetch {
            requested: state.map_hash.clone(),
            previous,
        });
        actions.push(LobbyAction::FetchCustom);
    }

    /// Feeds the `custom_image` answer (`None` on any failure). An invalid
    /// answer restores the previous hash so the next poll retries.
    pub fn on_custom_image(&mut self, image: Option<String>) -> Option<LobbyAction> {
        let pending = self.pending.take()?;
        if self.map_hash != pending.requested {
            return None;
        }
        if let Some(b64) = image.filter(|b64| !b64.is_empty()) {
            Some(LobbyAction::ShowCustom(b64))
        } else {
            self.map_hash = pending.previous;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn standard(map: &str, rotation: Option<Value>) -> LobbyState {
        LobbyState {
            kind: MapKind::Standard,
            map: Some(map.into()),
            rotation,
            map_hash: None,
            last_changer: None,
        }
    }

    fn custom(hash: &str) -> LobbyState {
        LobbyState {
            kind: MapKind::Custom,
            map: None,
            rotation: None,
            map_hash: Some(hash.into()),
            last_changer: Some("someone".into()),
        }
    }

    #[expect(clippy::needless_pass_by_value, reason = "called on temporaries")]
    fn assert_idle(actions: Vec<LobbyAction>) {
        assert_eq!(actions, Vec::new());
    }

    fn show(path: &str) -> LobbyAction {
        LobbyAction::ShowStandard {
            server_path: path.into(),
        }
    }

    #[test]
    fn rotation_is_normalised() {
        assert_eq!(normalize_rotation(&json!(90)), Some(90.0));
        assert_eq!(normalize_rotation(&json!("180")), Some(180.0));
        assert_eq!(normalize_rotation(&json!(-90)), Some(270.0));
        assert_eq!(normalize_rotation(&json!(359.6)), Some(0.0));
        assert_eq!(normalize_rotation(&json!(720.4)), Some(0.0));
        assert_eq!(normalize_rotation(&json!("")), Some(0.0));
        assert_eq!(normalize_rotation(&json!("abc")), None);
        assert_eq!(normalize_rotation(&json!("inf")), None);
        assert_eq!(normalize_rotation(&json!(null)), None);
        assert_eq!(normalize_rotation(&json!(true)), None);
    }

    #[test]
    fn new_standard_map_is_shown_once() {
        let mut s = LobbySession::new();
        let state = standard("A/B.png", None);
        assert_eq!(s.on_state(&state), vec![show("A/B.png")]);
        assert_idle(s.on_state(&state));
        assert!(s.is_current_standard("A/B.png"));
        assert!(!s.is_current_standard("C.png"));
    }

    #[test]
    fn empty_standard_map_hides_the_overlay() {
        let mut s = LobbySession::new();
        s.on_state(&standard("A.png", None));
        assert_eq!(s.on_state(&standard("", None)), vec![LobbyAction::HideMap]);
        // Fresh session already "hidden": an initial empty map is a no-op, as upstream.
        assert_idle(LobbySession::new().on_state(&standard("", None)));
    }

    #[test]
    fn rotation_applies_only_on_change() {
        let mut s = LobbySession::new();
        assert_eq!(
            s.on_state(&standard("", Some(json!("90")))),
            vec![LobbyAction::SetRotation(90.0)]
        );
        assert_idle(s.on_state(&standard("", Some(json!(90)))));
        assert_idle(s.on_state(&standard("", Some(json!("garbage")))));
        assert_idle(s.on_state(&standard("", None)));
        assert_eq!(
            s.on_state(&standard("", Some(json!(-90)))),
            vec![LobbyAction::SetRotation(270.0)]
        );
    }

    #[test]
    fn rotation_comes_before_the_map_action() {
        let mut s = LobbySession::new();
        assert_eq!(
            s.on_state(&standard("A.png", Some(json!(180)))),
            vec![LobbyAction::SetRotation(180.0), show("A.png")]
        );
    }

    #[test]
    fn local_share_prevents_rotation_echo() {
        let mut s = LobbySession::new();
        s.note_local_share(&MapShare::Hide, 90.0);
        assert_idle(s.on_state(&standard("", Some(json!(90)))));
    }

    #[test]
    fn custom_map_is_fetched_then_shown() {
        let mut s = LobbySession::new();
        assert_eq!(s.on_state(&custom("h1")), vec![LobbyAction::FetchCustom]);
        assert_eq!(
            s.on_custom_image(Some("QUJD".into())),
            Some(LobbyAction::ShowCustom("QUJD".into()))
        );
    }

    #[test]
    fn custom_with_same_hash_is_ignored() {
        let mut s = LobbySession::new();
        s.on_state(&custom("h1"));
        s.on_custom_image(Some("QUJD".into()));
        assert_idle(s.on_state(&custom("h1")));
        assert_eq!(s.on_state(&custom("h2")), vec![LobbyAction::FetchCustom]);
    }

    #[test]
    fn failed_custom_fetch_is_retried_on_next_poll() {
        let mut s = LobbySession::new();
        assert_eq!(s.on_state(&custom("h1")), vec![LobbyAction::FetchCustom]);
        assert_eq!(s.on_custom_image(None), None);
        assert_eq!(s.on_state(&custom("h1")), vec![LobbyAction::FetchCustom]);
        assert_eq!(s.on_custom_image(Some(String::new())), None);
        assert_eq!(s.on_state(&custom("h1")), vec![LobbyAction::FetchCustom]);
    }

    #[test]
    fn failed_fetch_restores_the_previous_hash() {
        let mut s = LobbySession::new();
        s.on_state(&custom("h1"));
        s.on_custom_image(Some("QUJD".into()));
        s.on_state(&custom("h2"));
        s.on_custom_image(None);
        // h1 is what is displayed: it must not be re-fetched, h2 must be.
        assert_idle(s.on_state(&custom("h1")));
        assert_eq!(s.on_state(&custom("h2")), vec![LobbyAction::FetchCustom]);
    }

    #[test]
    fn switching_to_standard_clears_custom_state() {
        let mut s = LobbySession::new();
        s.on_state(&custom("h1"));
        s.on_custom_image(Some("QUJD".into()));
        assert_eq!(s.on_state(&standard("A.png", None)), vec![show("A.png")]);
        assert_eq!(s.on_state(&custom("h1")), vec![LobbyAction::FetchCustom]);
        // And custom clears the standard memory, so the same standard map shows again.
        s.on_custom_image(Some("QUJD".into()));
        assert_eq!(s.on_state(&standard("A.png", None)), vec![show("A.png")]);
    }

    #[test]
    fn stale_custom_answer_is_dropped() {
        let mut s = LobbySession::new();
        s.on_state(&custom("h1"));
        s.on_state(&standard("A.png", None));
        assert_eq!(s.on_custom_image(Some("QUJD".into())), None);
        assert_eq!(s.on_custom_image(Some("QUJD".into())), None);
    }

    #[test]
    fn non_map_states_are_ignored() {
        let mut s = LobbySession::new();
        let state = LobbyState {
            kind: MapKind::Other,
            map: None,
            rotation: None,
            map_hash: None,
            last_changer: None,
        };
        assert_idle(s.on_state(&state));
        let mut missing = standard("", None);
        missing.map = None;
        assert_idle(s.on_state(&missing));
    }
}
