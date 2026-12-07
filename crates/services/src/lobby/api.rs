//! HTTP client for the lobby backend. The user token lives here and nowhere else.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use reqwest::header::HeaderValue;
use serde_json::{Map, Number, Value, json};

use super::pow;
use super::redact;
use crate::http::REQUEST_TIMEOUT;

pub const BASE_URL: &str = "https://dbdmap.lucaservers.com";
/// Custom lobby maps travel as base64 PNG; anything larger is refused (characters).
pub const MAX_MAP_PAYLOAD: usize = 20 * 1024 * 1024;
const MAX_ID_LEN: usize = 100;
const CHALLENGE_HEADER: &str = "l-content-sec";

#[derive(Debug, thiserror::Error)]
pub enum LobbyError {
    #[error("network error: {0}")]
    Network(String),
    #[error("server answered HTTP {0}")]
    Http(u16),
    #[error("server refused the request")]
    Rejected,
    #[error("unexpected server response: {0}")]
    InvalidResponse(&'static str),
    #[error("invalid argument: {0}")]
    InvalidInput(&'static str),
}

impl From<reqwest::Error> for LobbyError {
    fn from(e: reqwest::Error) -> Self {
        // Drop the URL: it is not secret today, but errors end up in logs.
        Self::Network(e.without_url().to_string())
    }
}

/// Install identity issued by `/api/register`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub token: String,
    pub id: Option<String>,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("token", &"<redacted>")
            .field("id", &self.id)
            .finish()
    }
}

/// Lobby id exactly as the server sent it (number or string): it is echoed
/// back with the same JSON type, since the server's comparison is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyId(Value);

impl LobbyId {
    fn from_response(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) if !s.is_empty() && s.len() <= MAX_ID_LEN => Some(Self(v.clone())),
            Value::Number(_) => Some(Self(v.clone())),
            _ => None,
        }
    }

    fn value(&self) -> Value {
        self.0.clone()
    }
}

impl From<u64> for LobbyId {
    fn from(n: u64) -> Self {
        Self(Value::from(n))
    }
}

impl fmt::Display for LobbyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Value::String(s) => f.write_str(s),
            other => write!(f, "{other}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lobby {
    pub id: LobbyId,
    pub code: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapKind {
    Standard,
    Custom,
    Other,
}

/// `getLobbyData` answer, tolerant of missing fields. `rotation` stays raw so
/// the session can apply upstream's coercions.
#[derive(Debug, Clone, PartialEq)]
pub struct LobbyState {
    pub kind: MapKind,
    pub map: Option<String>,
    pub rotation: Option<Value>,
    pub map_hash: Option<String>,
    pub last_changer: Option<String>,
}

impl LobbyState {
    /// Decodes a `getLobbyData` body; never fails, missing fields stay empty.
    pub fn from_response(body: &Value) -> Self {
        let kind = match body.get("type").and_then(Value::as_str) {
            Some("standard") => MapKind::Standard,
            Some("custom") => MapKind::Custom,
            _ => MapKind::Other,
        };
        Self {
            kind,
            map: body.get("map").and_then(Value::as_str).map(str::to_owned),
            rotation: body.get("rotation").filter(|v| !v.is_null()).cloned(),
            map_hash: body.get("map64hash").and_then(scalar_string),
            last_changer: body.get("last_changer").and_then(scalar_string),
        }
    }
}

/// What a local pick sends to the lobby.
#[derive(Clone, PartialEq, Eq)]
pub enum MapShare {
    /// Hide the overlay for everyone.
    Hide,
    /// Catalogue-relative path of a downloaded map.
    Standard(String),
    /// Raw image bytes of a custom map.
    Custom(Vec<u8>),
}

impl fmt::Debug for MapShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hide => f.write_str("Hide"),
            Self::Standard(path) => f.debug_tuple("Standard").field(path).finish(),
            Self::Custom(bytes) => write!(f, "Custom(<{} bytes>)", bytes.len()),
        }
    }
}

impl MapShare {
    /// `(map, type)` as expected by `setMap`.
    pub fn payload(&self) -> Result<(String, &'static str), LobbyError> {
        let too_large = LobbyError::InvalidInput("map payload too large");
        match self {
            Self::Hide => Ok((String::new(), "standard")),
            Self::Standard(path) if path.chars().count() > MAX_MAP_PAYLOAD => Err(too_large),
            Self::Standard(path) => Ok((path.clone(), "standard")),
            Self::Custom(bytes) if bytes.len().div_ceil(3) * 4 > MAX_MAP_PAYLOAD => Err(too_large),
            Self::Custom(bytes) => Ok((STANDARD.encode(bytes), "custom")),
        }
    }
}

type RegisterCallback = Box<dyn Fn(&Identity) + Send + Sync>;

struct Inner {
    http: reqwest::Client,
    base_url: String,
    identity: Mutex<Identity>,
    on_registered: RegisterCallback,
    registering: Mutex<Option<Shared<BoxFuture<'static, bool>>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lobby backend client. Cheap to clone; clones share identity and registration.
#[derive(Clone)]
pub struct LobbyApi {
    inner: Arc<Inner>,
}

impl fmt::Debug for LobbyApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LobbyApi")
            .field("base_url", &self.inner.base_url)
            .finish_non_exhaustive()
    }
}

impl LobbyApi {
    /// `on_registered` runs after a successful registration so the caller can persist the identity.
    pub fn new(
        http: reqwest::Client,
        base_url: impl Into<String>,
        identity: Identity,
        on_registered: impl Fn(&Identity) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                http,
                base_url: base_url.into().trim_end_matches('/').to_owned(),
                identity: Mutex::new(identity),
                on_registered: Box::new(on_registered),
                registering: Mutex::new(None),
            }),
        }
    }

    /// Registers this install once; concurrent callers share the same attempt.
    pub async fn ensure_registered(&self) -> bool {
        if self.inner.has_token() {
            return true;
        }
        let attempt = {
            let mut slot = lock(&self.inner.registering);
            slot.get_or_insert_with(|| {
                let weak = Arc::downgrade(&self.inner);
                register_attempt(weak).boxed().shared()
            })
            .clone()
        };
        attempt.await
    }

    pub async fn create(&self) -> Result<Lobby, LobbyError> {
        let body = self.post("createLobby", Map::new(), true).await?;
        parse_lobby(&body)
    }

    pub async fn join(&self, code: u64) -> Result<Lobby, LobbyError> {
        let body = self.post("joinRoom", fields([("code", json!(code))]), true).await?;
        parse_lobby(&body)
    }

    /// Creator only: `open == false` closes the lobby to new players.
    pub async fn set_open(&self, id: &LobbyId, open: bool) -> Result<(), LobbyError> {
        let f = fields([("id", id.value()), ("status", json!(open))]);
        self.post("setCloseStatus", f, false).await.map(drop)
    }

    pub async fn leave(&self, id: &LobbyId) -> Result<(), LobbyError> {
        self.post("leaveRoom", fields([("id", id.value())]), false)
            .await
            .map(drop)
    }

    pub async fn set_map(&self, id: &LobbyId, share: &MapShare, rotation: f64) -> Result<(), LobbyError> {
        let (map, kind) = share.payload()?;
        let rotation = if rotation.is_finite() { rotation } else { 0.0 };
        let f = fields([
            ("id", id.value()),
            ("map", json!(map)),
            ("type", json!(kind)),
            ("rotation", number(rotation)),
        ]);
        self.post("setMap", f, false).await.map(drop)
    }

    pub async fn get(&self, id: &LobbyId) -> Result<LobbyState, LobbyError> {
        let body = self.post("getLobbyData", fields([("id", id.value())]), false).await?;
        Ok(LobbyState::from_response(&body))
    }

    /// Base64 image of the lobby's current custom map.
    pub async fn custom_image(&self, id: &LobbyId) -> Result<String, LobbyError> {
        let body = self
            .post("getLobbyCustomImage", fields([("id", id.value())]), false)
            .await?;
        match body.get("map") {
            Some(Value::String(map)) => Ok(map.clone()),
            _ => Err(LobbyError::InvalidResponse("missing custom map")),
        }
    }

    async fn post(&self, endpoint: &str, extra: Map<String, Value>, challenge: bool) -> Result<Value, LobbyError> {
        let inner = &self.inner;
        if !self.ensure_registered().await {
            tracing::debug!(endpoint, "sending lobby request without a registered token");
        }
        // Fields may override `user`, as upstream's object spread did.
        let mut body = Map::new();
        body.insert("user".into(), Value::from(inner.token()));
        body.extend(extra);

        let result = self.send(endpoint, &body, challenge).await;
        if let Err(e) = &result {
            let fields = redact(&Value::Object(body));
            tracing::warn!(endpoint, error = %e, %fields, "lobby request failed");
        }
        result
    }

    async fn send(&self, endpoint: &str, body: &Map<String, Value>, challenge: bool) -> Result<Value, LobbyError> {
        let inner = &self.inner;
        let mut request = inner
            .http
            .post(inner.url(&format!("/api/{endpoint}")))
            .timeout(REQUEST_TIMEOUT)
            .json(body);
        if challenge {
            request = request.header(CHALLENGE_HEADER, self.verification_header().await);
        }
        let response = request.send().await?;
        let status = response.status();
        if status.as_u16() >= 400 {
            return Err(LobbyError::Http(status.as_u16()));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|_| LobbyError::InvalidResponse("not JSON"))?;
        match body.get("ok") {
            Some(Value::Bool(true)) => Ok(body),
            Some(Value::Bool(false)) => Err(LobbyError::Rejected),
            _ => Err(LobbyError::InvalidResponse("missing `ok`")),
        }
    }

    /// Fetches the challenge and solves it off the async runtime. Any failure
    /// yields the `-1` marker: the request is still sent, as upstream did.
    async fn verification_header(&self) -> HeaderValue {
        let digest = pow::body_digest();
        let payload = match self.inner.get_json("/api/challange", &[("data", &digest)]).await {
            Ok(payload) => payload,
            Err(e) => {
                tracing::warn!(error = %e, "lobby challenge failed");
                return failed_header();
            }
        };
        let solved = tokio::task::spawn_blocking(move || pow::verification_header(&digest, &payload)).await;
        solved
            .ok()
            .flatten()
            .and_then(|header| HeaderValue::from_str(&header).ok())
            .unwrap_or_else(failed_header)
    }
}

impl Inner {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn token(&self) -> String {
        lock(&self.identity).token.clone()
    }

    fn has_token(&self) -> bool {
        !lock(&self.identity).token.is_empty()
    }

    async fn get_json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, LobbyError> {
        let response = self
            .http
            .get(self.url(path))
            .query(query)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let status = response.status();
        if status.as_u16() >= 400 {
            return Err(LobbyError::Http(status.as_u16()));
        }
        response
            .json()
            .await
            .map_err(|_| LobbyError::InvalidResponse("not JSON"))
    }

    async fn register(&self) -> bool {
        let body = match self.get_json("/api/register", &[]).await {
            Ok(body) => body,
            Err(e) => {
                tracing::warn!(error = %e, "lobby registration failed");
                return false;
            }
        };
        let Some(token) = body.get("token").and_then(Value::as_str).filter(|t| !t.is_empty()) else {
            tracing::warn!("lobby registration returned no token");
            return false;
        };
        let identity = {
            let mut guard = lock(&self.identity);
            token.clone_into(&mut guard.token);
            if let Some(id) = body.get("id").filter(|v| is_truthy_id(v)).and_then(id_string) {
                guard.id = Some(id);
            }
            guard.clone()
        };
        (self.on_registered)(&identity);
        true
    }
}

async fn register_attempt(weak: Weak<Inner>) -> bool {
    let Some(inner) = weak.upgrade() else {
        return false;
    };
    let registered = inner.register().await;
    *lock(&inner.registering) = None;
    registered
}

fn failed_header() -> HeaderValue {
    HeaderValue::from_static(pow::FAILED_HEADER)
}

fn fields<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        Value::from(v as i64)
    } else {
        Number::from_f64(v).map_or_else(|| Value::from(0), Value::Number)
    }
}

fn is_truthy_id(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false)) && v.as_f64() != Some(0.0) && v.as_str() != Some("")
}

/// Number or non-empty string → canonical string.
fn id_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() && s.len() <= MAX_ID_LEN => Some(s.clone()),
        Value::Number(n) => n
            .as_i64()
            .map(|i| i.to_string())
            .or_else(|| n.as_u64().map(|u| u.to_string()))
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 9e15)
                    .map(|f| (f as i64).to_string())
            }),
        _ => None,
    }
}

fn scalar_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_lobby(body: &Value) -> Result<Lobby, LobbyError> {
    let id = body
        .get("id")
        .and_then(LobbyId::from_response)
        .ok_or(LobbyError::InvalidResponse("missing lobby id"))?;
    let code = body
        .get("code")
        .and_then(id_string)
        .ok_or(LobbyError::InvalidResponse("missing lobby code"))?;
    Ok(Lobby { id, code })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn api_with(server: &MockServer, token: &str) -> (LobbyApi, Arc<Mutex<Vec<Identity>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let api = LobbyApi::new(
            reqwest::Client::new(),
            server.uri(),
            Identity {
                token: token.into(),
                id: None,
            },
            move |identity| lock(&sink).push(identity.clone()),
        );
        (api, seen)
    }

    async fn challenge_mock(server: &MockServer) {
        let nonce = pow::sha256_hex("d5")[..1].to_owned();
        Mock::given(method("GET"))
            .and(path("/api/challange"))
            .and(query_param("data", pow::body_digest()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": "d", "nonce": nonce, "difficulty": 1, "token": "ctk"})),
            )
            .mount(server)
            .await;
    }

    async fn requests_to(server: &MockServer, endpoint: &str) -> Vec<wiremock::Request> {
        let target = format!("/api/{endpoint}");
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.url.path() == target)
            .collect()
    }

    #[tokio::test]
    async fn registers_then_uses_the_token_and_notifies() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/register"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": "tok", "id": 77})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/leaveRoom"))
            .and(body_json(json!({"user": "tok", "id": 5})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;
        let (api, seen) = api_with(&server, "");

        api.leave(&LobbyId::from(5)).await.unwrap();

        assert_eq!(
            *lock(&seen),
            vec![Identity {
                token: "tok".into(),
                id: Some("77".into())
            }]
        );
        assert!(api.ensure_registered().await);
    }

    #[tokio::test]
    async fn concurrent_registrations_share_one_attempt() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/register"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(100))
                    .set_body_json(json!({"token": "tok"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let api = LobbyApi::new(reqwest::Client::new(), server.uri(), Identity::default(), move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });

        let (a, b, c) = tokio::join!(
            api.ensure_registered(),
            api.ensure_registered(),
            api.ensure_registered()
        );

        assert!(a && b && c);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failed_registration_still_sends_the_request_and_can_retry() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/register"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/leaveRoom"))
            .and(body_json(json!({"user": "", "id": 5})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&server)
            .await;
        let (api, seen) = api_with(&server, "");

        api.leave(&LobbyId::from(5)).await.unwrap();
        assert!(!api.ensure_registered().await);
        assert!(lock(&seen).is_empty());
    }

    #[tokio::test]
    async fn challenge_header_only_on_create_and_join() {
        let server = MockServer::start().await;
        challenge_mock(&server).await;
        let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
        Mock::given(method("POST"))
            .and(path("/api/createLobby"))
            .and(body_json(json!({"user": "tok"})))
            .respond_with(ok(json!({"ok": true, "id": 12, "code": "345"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/joinRoom"))
            .and(body_json(json!({"user": "tok", "code": 345})))
            .respond_with(ok(json!({"ok": true, "id": "12", "code": 345})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/setCloseStatus"))
            .and(body_json(json!({"user": "tok", "id": "12", "status": false})))
            .respond_with(ok(json!({"ok": true})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/leaveRoom"))
            .respond_with(ok(json!({"ok": true})))
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        let created = api.create().await.unwrap();
        assert_eq!(
            created,
            Lobby {
                id: LobbyId::from(12),
                code: "345".into()
            }
        );
        let joined = api.join(345).await.unwrap();
        assert_eq!(
            joined,
            Lobby {
                id: LobbyId(json!("12")),
                code: "345".into()
            }
        );
        assert_eq!(joined.id.to_string(), created.id.to_string());
        // Echoed with the type the server used: string here.
        api.set_open(&joined.id, false).await.unwrap();
        api.leave(&joined.id).await.unwrap();

        let digest = pow::body_digest();
        for endpoint in ["createLobby", "joinRoom"] {
            let requests = requests_to(&server, endpoint).await;
            let value = requests[0]
                .headers
                .get(CHALLENGE_HEADER)
                .expect("header")
                .to_str()
                .unwrap();
            assert!(
                value.starts_with(&format!(
                    "target=\"(body)\" digest=\"SHA256{digest}\" token=\"ctk\" answer=\""
                )),
                "{value}"
            );
        }
        for endpoint in ["setCloseStatus", "leaveRoom"] {
            assert!(
                requests_to(&server, endpoint).await[0]
                    .headers
                    .get(CHALLENGE_HEADER)
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn failed_challenge_sends_minus_one_and_still_posts() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/challange"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/createLobby"))
            .and(header(CHALLENGE_HEADER, "-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true, "id": 1, "code": 2})))
            .expect(1)
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        assert_eq!(
            api.create().await.unwrap(),
            Lobby {
                id: LobbyId::from(1),
                code: "2".into()
            }
        );
    }

    #[tokio::test]
    async fn unsolvable_challenge_sends_minus_one() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/challange"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"nonce": "0000000", "difficulty": 7, "data": "x"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/joinRoom"))
            .and(header(CHALLENGE_HEADER, "-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true, "id": 1, "code": 2})))
            .expect(1)
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        api.join(2).await.unwrap();
    }

    #[tokio::test]
    async fn fields_may_override_user() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/leaveRoom"))
            .and(body_json(json!({"user": "other", "id": 1})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        let mut f = fields([("id", json!(1))]);
        f.insert("user".into(), json!("other"));
        api.post("leaveRoom", f, false).await.unwrap();
    }

    #[tokio::test]
    async fn errors_are_typed() {
        let server = MockServer::start().await;
        let reply = |status: u16, body: &str| ResponseTemplate::new(status).set_body_string(body.to_owned());
        Mock::given(method("POST"))
            .and(path("/api/leaveRoom"))
            .respond_with(reply(404, "{}"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/setCloseStatus"))
            .respond_with(reply(200, r#"{"ok":false}"#))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/getLobbyData"))
            .respond_with(reply(200, "<html>"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/getLobbyCustomImage"))
            .respond_with(reply(200, r#"{"ok":1}"#))
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        let one = LobbyId::from(1);
        assert!(matches!(api.leave(&one).await, Err(LobbyError::Http(404))));
        assert!(matches!(api.set_open(&one, true).await, Err(LobbyError::Rejected)));
        assert!(matches!(api.get(&one).await, Err(LobbyError::InvalidResponse(_))));
        assert!(matches!(
            api.custom_image(&one).await,
            Err(LobbyError::InvalidResponse(_))
        ));
        assert_eq!(LobbyId::from_response(&json!("")), None);
        assert_eq!(LobbyId::from_response(&json!(null)), None);
        assert_eq!(LobbyId::from_response(&json!("x".repeat(101))), None);

        let dead = LobbyApi::new(
            reqwest::Client::new(),
            "http://127.0.0.1:9",
            Identity {
                token: "tok".into(),
                id: None,
            },
            |_| {},
        );
        assert!(matches!(
            dead.leave(&LobbyId::from(1)).await,
            Err(LobbyError::Network(_))
        ));
    }

    #[tokio::test]
    async fn get_and_custom_image_parse_tolerantly() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/getLobbyData"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"ok": true, "type": "custom", "rotation": "90", "map64hash": 123, "last_changer": "u"}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/getLobbyCustomImage"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true, "map": "QUJD"})))
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        let nine = LobbyId::from(9);
        let state = api.get(&nine).await.unwrap();
        assert_eq!(state.kind, MapKind::Custom);
        assert_eq!(state.rotation, Some(json!("90")));
        assert_eq!(state.map_hash.as_deref(), Some("123"));
        assert_eq!(state.last_changer.as_deref(), Some("u"));
        assert_eq!(api.custom_image(&nine).await.unwrap(), "QUJD");
    }

    #[tokio::test]
    async fn set_map_sends_the_share_payload() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/setMap"))
            .and(body_json(
                json!({"user": "tok", "id": 3, "map": "QUJD", "type": "custom", "rotation": 90}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;
        let (api, _) = api_with(&server, "tok");

        api.set_map(&LobbyId::from(3), &MapShare::Custom(b"ABC".to_vec()), 90.0)
            .await
            .unwrap();
    }

    #[test]
    fn map_share_payloads() {
        assert_eq!(MapShare::Hide.payload().unwrap(), (String::new(), "standard"));
        assert_eq!(
            MapShare::Standard("A/B.png".into()).payload().unwrap(),
            ("A/B.png".into(), "standard")
        );
        assert_eq!(
            MapShare::Custom(b"ABC".to_vec()).payload().unwrap(),
            ("QUJD".into(), "custom")
        );
        let limit_bytes = MAX_MAP_PAYLOAD / 4 * 3;
        assert!(MapShare::Custom(vec![0; limit_bytes]).payload().is_ok());
        assert!(matches!(
            MapShare::Custom(vec![0; limit_bytes + 1]).payload(),
            Err(LobbyError::InvalidInput(_))
        ));
        assert!(matches!(
            MapShare::Standard("x".repeat(MAX_MAP_PAYLOAD + 1)).payload(),
            Err(LobbyError::InvalidInput(_))
        ));
    }

    #[test]
    fn debug_output_hides_secrets() {
        let identity = Identity {
            token: "supersecret".into(),
            id: None,
        };
        assert!(!format!("{identity:?}").contains("supersecret"));
        assert!(!format!("{:?}", MapShare::Custom(vec![7; 3])).contains('7'));
    }
}
