//! Lobby backend client and poll state machine.
//!
//! Reference behaviour: `docs/upstream/shell.md` §7.1 (client, proof of work)
//! and `docs/upstream/ui.md` §3 (poll protocol).

mod api;
pub mod pow;
mod session;

use std::time::Duration;

use serde_json::{Map, Value};

pub use api::{
    BASE_URL, Identity, Lobby, LobbyApi, LobbyError, LobbyId, LobbyState, MAX_MAP_PAYLOAD, MapKind, MapShare,
};
pub use session::{LobbyAction, LobbySession, normalize_rotation};

/// Lobby state is polled only while joined.
pub const POLL_INTERVAL: Duration = Duration::from_secs(15);

/// Copy of a request/response object that is safe to log: tokens are never
/// written out and long (base64 map) strings are reduced to their length.
pub fn redact(value: &Value) -> Value {
    let Value::Object(obj) = value else {
        return value.clone();
    };
    let redacted: Map<String, Value> = obj
        .iter()
        .map(|(key, v)| {
            let v = match v {
                _ if key == "user" || key == "token" => Value::from("<redacted>"),
                Value::String(s) if s.chars().count() > 200 => Value::from(format!("<{} chars>", s.chars().count())),
                other => other.clone(),
            };
            (key.clone(), v)
        })
        .collect();
    Value::Object(redacted)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn redact_hides_the_token_and_long_payloads() {
        let out = redact(&json!({"user": "secret", "token": "t", "map": "x".repeat(500), "id": 3}));
        assert_eq!(
            out,
            json!({"user": "<redacted>", "token": "<redacted>", "map": "<500 chars>", "id": 3})
        );
        assert_eq!(redact(&json!("plain")), json!("plain"));
    }
}
