use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::NaiveDate;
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
            "/projects/{project_id}/milestones",
            get(list_milestones).post(create_milestone),
        )
        .route("/milestones/{id}", get(get_milestone).put(update_milestone))
}

#[derive(Debug, Deserialize)]
struct CreateMilestone {
    name: String,
    #[serde(default)]
    description: String,
    parent_id: Option<Uuid>,
    start_on: Option<NaiveDate>,
    due_on: Option<NaiveDate>,
}

async fn list_milestones(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<Uuid>,
        bool,
        Option<NaiveDate>,
        Option<NaiveDate>,
    )> = sqlx::query_as(
        r#"
            SELECT id, name, description, parent_id, is_completed, start_on, due_on
            FROM milestones WHERE project_id = $1 ORDER BY due_on NULLS LAST, name
            "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(
            |(id, name, description, parent_id, is_completed, start_on, due_on)| {
                json!({
                    "id": id, "name": name, "description": description, "parent_id": parent_id,
                    "is_completed": is_completed, "start_on": start_on, "due_on": due_on
                })
            }
        )
        .collect::<Vec<_>>())))
}

async fn create_milestone(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateMilestone>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("project.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO milestones (project_id, parent_id, name, description, start_on, due_on)
        VALUES ($1, $2, $3, $4, $5, $6) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.start_on)
    .bind(body.due_on)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn get_milestone(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, String, bool)> = sqlx::query_as(
        r#"SELECT id, project_id, name, description, is_completed FROM milestones WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, is_completed)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "project_id": project_id, "name": name, "description": description, "is_completed": is_completed }),
    ))
}

#[derive(Debug, Deserialize)]
struct UpdateMilestone {
    name: Option<String>,
    description: Option<String>,
    is_completed: Option<bool>,
    start_on: Option<NaiveDate>,
    due_on: Option<NaiveDate>,
}

async fn update_milestone(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateMilestone>,
) -> AppResult<Json<Value>> {
    user.require("project.manage")?;
    let n = sqlx::query(
        r#"
        UPDATE milestones SET
          name = COALESCE($2, name),
          description = COALESCE($3, description),
          is_completed = COALESCE($4, is_completed),
          start_on = COALESCE($5, start_on),
          due_on = COALESCE($6, due_on)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.description.as_deref())
    .bind(body.is_completed)
    .bind(body.start_on)
    .bind(body.due_on)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_milestone(State(state), user, Path(id)).await
}


