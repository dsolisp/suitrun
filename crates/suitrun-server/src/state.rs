use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::config::Config;

/// Fixed production GitHub REST API base. Not configurable from env (SSRF).
pub const GITHUB_API_BASE: &str = "https://api.github.com";

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<Config>,
    pub run_events: broadcast::Sender<RunEvent>,
    pub http: reqwest::Client,
    /// GitHub REST API base (no trailing slash). Production is always
    /// [`GITHUB_API_BASE`]; tests may override via [`AppState::with_github_api_base`].
    pub github_api_base: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RunEvent {
    pub run_id: Uuid,
    pub kind: String,
    pub payload: serde_json::Value,
}

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Shared outbound HTTP builder (AI labeling, embeddings). Timeouts required; issue #33.
pub fn http_client_builder() -> reqwest::ClientBuilder {
    crate::tls::ensure_crypto_provider();
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
}

pub fn http_client() -> reqwest::Client {
    http_client_builder().build().expect("reqwest client")
}

impl AppState {
    pub fn new(db: PgPool, config: Config) -> Self {
        let (run_events, _) = broadcast::channel(256);
        Self {
            db,
            config: Arc::new(config),
            run_events,
            http: http_client(),
            github_api_base: GITHUB_API_BASE.into(),
        }
    }

    /// Test-only seam to point GitHub issue create at a mock listener.
    #[cfg(test)]
    pub fn with_github_api_base(mut self, base: impl Into<String>) -> Self {
        self.github_api_base = base.into().trim_end_matches('/').to_string();
        self
    }
}
