use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::config::Config;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<Config>,
    pub run_events: broadcast::Sender<RunEvent>,
    pub http: reqwest::Client,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RunEvent {
    pub run_id: Uuid,
    pub kind: String,
    pub payload: serde_json::Value,
}

pub const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
pub const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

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
        }
    }
}
