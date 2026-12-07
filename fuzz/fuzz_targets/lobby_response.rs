//! Answers of the lobby server (`getLobbyData`, `/api/challange`): any JSON it
//! sends is decoded without panicking and within the documented bounds.
#![no_main]

use dbd_services::lobby::pow::{Challenge, compute_nonce, sha256_hex};
use dbd_services::lobby::{LobbySession, LobbyState, normalize_rotation, redact};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|data: &[u8]| {
    let Ok(body) = serde_json::from_slice::<Value>(data) else {
        return;
    };

    let state = LobbyState::from_response(&body);
    if let Some(degrees) = state.rotation.as_ref().and_then(normalize_rotation) {
        assert!((0.0..360.0).contains(&degrees), "rotation {degrees} from {body}");
    }
    let mut session = LobbySession::new();
    for _ in 0..2 {
        let _ = session.on_state(&state);
    }

    if let Some(challenge) = Challenge::from_payload(&body) {
        assert!(challenge.difficulty >= 1, "{challenge:?}");
        // The search is bounded but slow at the top difficulties: solve the cheap ones only.
        if challenge.difficulty <= 2
            && let Some(answer) = compute_nonce(&challenge)
        {
            let digest = sha256_hex(&format!("{}{answer}", challenge.data));
            assert!(
                digest.starts_with(&challenge.nonce),
                "{challenge:?} answered by {answer}"
            );
        }
    }

    let _ = redact(&body);
});
