use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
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
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{project_id}/shared-steps",
            get(list_shared_steps).post(create_shared_step),
        )
        .route(
            "/shared-steps/{id}",
            get(get_shared_step)
                .put(update_shared_step)
                .delete(delete_shared_step),
        )
}

#[derive(Debug, Deserialize)]
struct CreateSharedStep {
    name: String,
    #[serde(default)]
    content: Value,
}

async fn list_shared_steps(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, Value, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, content, updated_at FROM shared_steps WHERE project_id = $1 ORDER BY name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, content, updated_at)| {
            json!({ "id": id, "name": name, "content": content, "updated_at": updated_at, "project_id": project_id })
        })
        .collect::<Vec<_>>())))
}

async fn create_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;
    let content = if body.content.is_null() {
        json!([])
    } else {
        body.content
    };
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO shared_steps (project_id, name, content) VALUES ($1, $2, $3) RETURNING id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .bind(&content)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn get_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, Value)> =
        sqlx::query_as(r#"SELECT id, project_id, name, content FROM shared_steps WHERE id = $1"#)
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some((id, project_id, name, content)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "project_id": project_id, "name": name, "content": content }),
    ))
}

async fn update_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let n = sqlx::query(
        r#"UPDATE shared_steps SET name = $2, content = $3, updated_at = now() WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.content)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_shared_step(State(state), user, Path(id)).await
}

async fn delete_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let n = sqlx::query("DELETE FROM shared_steps WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}


