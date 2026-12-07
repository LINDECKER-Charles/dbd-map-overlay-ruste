//! Blocking HTTP downloads with progress, on the caller's thread.

use std::io::Read;
use std::time::Duration;

use ureq::Agent;

/// Connect, response and per-read idle timeout: a stalled transfer fails
/// after this long without data, a slow but live one is never cut.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: u32 = 5;
const CHUNK: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchError {
    #[error("HTTP {0}")]
    Status(u16),
    #[error("{0}")]
    Transport(String),
}

impl FetchError {
    /// Retrying the same URL cannot help (HuggingFace answers 401 for an unknown repository).
    pub fn is_permanent(&self) -> bool {
        matches!(self, Self::Status(401 | 403 | 404))
    }
}

impl From<ureq::Error> for FetchError {
    fn from(error: ureq::Error) -> Self {
        match error {
            ureq::Error::StatusCode(code) => Self::Status(code),
            other => Self::Transport(other.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HttpClient {
    agent: Agent,
}

impl Default for HttpClient {
    fn default() -> Self {
        let config = Agent::config_builder()
            .timeout_connect(Some(IDLE_TIMEOUT))
            .timeout_recv_response(Some(IDLE_TIMEOUT))
            .timeout_per_read(Some(IDLE_TIMEOUT))
            .max_redirects(MAX_REDIRECTS)
            .user_agent(concat!("dbd-ocr/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: Agent::new_with_config(config),
        }
    }
}

impl HttpClient {
    /// GETs `url` into memory. `on_progress(received, total)` runs after every
    /// chunk; `total` is the `Content-Length`, when the server sends one.
    pub fn get(&self, url: &str, on_progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>, FetchError> {
        let response = self.agent.get(url).call()?;
        let total = response.body().content_length();
        let mut reader = response.into_body().into_reader();
        let mut body = Vec::with_capacity(total.map_or(0, |t| usize::try_from(t).unwrap_or(0)));
        let mut chunk = vec![0u8; CHUNK];
        loop {
            let read = reader
                .read(&mut chunk)
                .map_err(|e| FetchError::Transport(e.to_string()))?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
            on_progress(body.len() as u64, total);
        }
        Ok(body)
    }
}
