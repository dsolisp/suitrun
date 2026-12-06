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
            "/projects/{project_id}/plans",
            get(list_plans).post(create_plan),
        )
        .route("/plans/{id}", get(get_plan).put(update_plan))
}

#[derive(Debug, Deserialize)]
struct CreatePlan {
    name: String,
    #[serde(default)]
    description: String,
    milestone_id: Option<Uuid>,
}

async fn list_plans(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, String, Option<Uuid>, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, description, milestone_id, created_at FROM plans WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, description, milestone_id, created_at)| {
            json!({ "id": id, "name": name, "description": description, "milestone_id": milestone_id, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

async fn create_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("runs.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO plans (project_id, milestone_id, name, description, created_by) VALUES ($1,$2,$3,$4,$5) RETURNING id"#,
    )
    .bind(project_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn get_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, project_id, name, description, milestone_id FROM plans WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, milestone_id)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "project_id": project_id, "name": name, "description": description, "milestone_id": milestone_id }),
    ))
}

async fn update_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<Json<Value>> {
    user.require("runs.manage")?;
    let n = sqlx::query(
        r#"UPDATE plans SET name = $2, description = $3, milestone_id = $4 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.milestone_id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_plan(State(state), user, Path(id)).await
}


