//! Shared HTTP client settings.

use std::time::Duration;

/// Upstream used one 15 s timeout for every request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Builds the client shared by all services. The user agent names the app
/// generically, never the user.
pub fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("dbd-map-overlay/", env!("CARGO_PKG_VERSION")))
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .build()
}
