use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::AppResult,
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{project_id}/configuration-groups",
            get(list_config_groups).post(create_config_group),
        )
        .route(
            "/configuration-groups/{group_id}/configurations",
            get(list_configurations).post(create_configuration),
        )
}

#[derive(Debug, Deserialize)]
struct NamedBody {
    name: String,
}

async fn list_config_groups(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, name FROM configuration_groups WHERE project_id = $1 ORDER BY name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "project_id": project_id }))
        .collect::<Vec<_>>())))
}

async fn create_config_group(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("project.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO configuration_groups (project_id, name) VALUES ($1, $2) RETURNING id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name })),
    ))
}

async fn list_configurations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(group_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as(r#"SELECT id, name FROM configurations WHERE group_id = $1 ORDER BY name"#)
            .bind(group_id)
            .fetch_all(&state.db)
            .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "group_id": group_id }))
        .collect::<Vec<_>>())))
}

async fn create_configuration(
    State(state): State<AppState>,
    user: AuthUser,
    Path(group_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("project.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO configurations (group_id, name) VALUES ($1, $2) RETURNING id"#,
    )
    .bind(group_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "group_id": group_id })),
    ))
}


