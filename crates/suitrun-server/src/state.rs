use std::collections::HashMap;
use std::sync::Arc;

use sqlx::PgPool;
use tokio::sync::{Mutex, broadcast};
use uuid::Uuid;

use crate::config::Config;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<Config>,
    pub run_events: broadcast::Sender<RunEvent>,
    pub presence: Arc<Mutex<HashMap<Uuid, Vec<Presence>>>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RunEvent {
    pub run_id: Uuid,
    pub kind: String,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Presence {
    pub user_id: Uuid,
    pub display_name: String,
    pub test_id: Option<Uuid>,
}

impl AppState {
    pub fn new(db: PgPool, config: Config) -> Self {
        let (run_events, _) = broadcast::channel(256);
        Self {
            db,
            config: Arc::new(config),
            run_events,
            presence: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}
