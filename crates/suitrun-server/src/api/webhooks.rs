use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    state::AppState,
    webhooks::ping_webhook,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{project_id}/webhooks",
            get(list_webhooks).post(create_webhook),
        )
        .route("/webhooks/{id}", put(update_webhook).delete(delete_webhook))
        .route("/webhooks/{id}/ping", post(ping_webhook_handler))
}

async fn ping_webhook_handler(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    Ok(Json(ping_webhook(&state, id).await?))
}


#[derive(Debug, Deserialize)]
struct CreateWebhook {
    url: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default = "default_true")]
    is_active: bool,
}

fn default_true() -> bool {
    true
}

async fn list_webhooks(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let rows: Vec<(Uuid, String, Vec<String>, bool, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, url, events, is_active, created_at)| {
            json!({ "id": id, "url": url, "events": events, "is_active": is_active, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

async fn create_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("integrations.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, is_active)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "url": body.url, "events": body.events })),
    ))
}

async fn update_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let n = sqlx::query(
        r#"UPDATE webhooks SET url = $2, secret = $3, events = $4, is_active = $5 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(json!({ "id": id, "updated": true })))
}

async fn delete_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("integrations.manage")?;
    let n = sqlx::query("DELETE FROM webhooks WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}


