use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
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
            "/projects/{project_id}/folders",
            get(list_folders).post(create_folder),
        )
        .route("/folders/{id}", put(update_folder).delete(delete_folder))
}

#[derive(Debug, Deserialize)]
struct CreateFolder {
    name: String,
    parent_id: Option<Uuid>,
    #[serde(default)]
    position: i32,
}

async fn list_folders(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, Option<Uuid>, String, i32)> = sqlx::query_as(
        r#"SELECT id, parent_id, name, position FROM folders WHERE project_id = $1 ORDER BY position, name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, parent_id, name, position)| {
            json!({ "id": id, "parent_id": parent_id, "name": name, "position": position, "project_id": project_id })
        })
        .collect::<Vec<_>>())))
}

async fn create_folder(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateFolder>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO folders (project_id, parent_id, name, position) VALUES ($1, $2, $3, $4) RETURNING id"#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.name)
    .bind(body.position)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({ "id": id, "project_id": project_id, "name": body.name, "parent_id": body.parent_id }),
        ),
    ))
}

#[derive(Debug, Deserialize)]
struct UpdateFolder {
    name: Option<String>,
    parent_id: Option<Uuid>,
    position: Option<i32>,
}

async fn update_folder(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateFolder>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let n = sqlx::query(
        r#"
        UPDATE folders SET
          name = COALESCE($2, name),
          parent_id = COALESCE($3, parent_id),
          position = COALESCE($4, position)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.parent_id)
    .bind(body.position)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(json!({ "id": id, "updated": true })))
}

async fn delete_folder(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let n = sqlx::query("DELETE FROM folders WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}


