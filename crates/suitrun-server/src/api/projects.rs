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
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project).put(update_project).delete(delete_project),
        )
}

#[derive(Debug, Deserialize)]
struct CreateProject {
    key: String,
    name: String,
    #[serde(default)]
    description: String,
}

pub(crate) async fn list_projects_json(state: &AppState) -> AppResult<Value> {
    let rows: Vec<(Uuid, String, String, String, i64, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, key, name, description, case_counter, created_at FROM projects ORDER BY name"#,
    )
    .fetch_all(&state.db)
    .await?;

    Ok(json!(rows
        .into_iter()
        .map(|(id, key, name, description, case_counter, created_at)| {
            json!({
                "id": id, "key": key, "name": name, "description": description,
                "case_counter": case_counter, "created_at": created_at
            })
        })
        .collect::<Vec<_>>()))
}

async fn list_projects(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    Ok(Json(list_projects_json(&state).await?))
}

async fn create_project(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<CreateProject>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("project.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO projects (key, name, description) VALUES ($1, $2, $3) RETURNING id"#,
    )
    .bind(&body.key)
    .bind(&body.name)
    .bind(&body.description)
    .fetch_one(&state.db)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(db) if db.constraint().is_some() => {
            AppError::Conflict("project key already exists".into())
        }
        other => AppError::from(other),
    })?;

    // Default root folder
    sqlx::query(
        r#"INSERT INTO folders (project_id, parent_id, name, position) VALUES ($1, NULL, 'Root', 0)"#,
    )
    .bind(id)
    .execute(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "key": body.key, "name": body.name })),
    ))
}

async fn get_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, String, String, String, i64)> = sqlx::query_as(
        r#"SELECT id, key, name, description, case_counter FROM projects WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, key, name, description, case_counter)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "key": key, "name": name, "description": description, "case_counter": case_counter }),
    ))
}

#[derive(Debug, Deserialize)]
struct UpdateProject {
    name: Option<String>,
    description: Option<String>,
    defect_url_template: Option<String>,
}

async fn update_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateProject>,
) -> AppResult<Json<Value>> {
    user.require("project.manage")?;
    let n = sqlx::query(
        r#"
        UPDATE projects SET
          name = COALESCE($2, name),
          description = COALESCE($3, description),
          defect_url_template = COALESCE($4, defect_url_template),
          updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.description.as_deref())
    .bind(body.defect_url_template.as_deref())
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_project(State(state), user, Path(id)).await
}

async fn delete_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("project.manage")?;
    let n = sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}


