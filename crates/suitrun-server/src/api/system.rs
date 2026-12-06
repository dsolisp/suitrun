use axum::{extract::State, Json};
use serde_json::{json, Value};

use crate::{
    auth::{login, AuthUser, LoginRequest},
    error::AppResult,
    state::AppState,
};

pub(crate) async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "suitrun" }))
}

pub(crate) async fn auth_login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> AppResult<Json<Value>> {
    let resp = login(&state, body).await?;
    Ok(Json(json!(resp)))
}

pub(crate) async fn auth_me(user: AuthUser) -> Json<Value> {
    Json(json!(user))
}
