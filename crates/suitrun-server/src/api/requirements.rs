use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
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
            "/projects/{project_id}/requirements",
            get(list_requirements).post(create_requirement),
        )
        .route(
            "/requirements/{id}",
            get(get_requirement)
                .put(update_requirement)
                .delete(delete_requirement),
        )
        .route(
            "/requirements/{id}/cases",
            axum::routing::post(link_requirement_cases).delete(unlink_requirement_case),
        )
}

#[derive(Debug, Deserialize)]
struct CreateRequirement {
    external_key: String,
    title: String,
    #[serde(default)]
    description: String,
    parent_id: Option<Uuid>,
}

async fn list_requirements(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, external_key, title, description, parent_id FROM requirements WHERE project_id = $1 ORDER BY external_key"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, external_key, title, description, parent_id)| {
            json!({ "id": id, "external_key": external_key, "title": title, "description": description, "parent_id": parent_id })
        })
        .collect::<Vec<_>>())))
}

async fn create_requirement(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("requirements.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO requirements (project_id, parent_id, external_key, title, description)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.external_key)
    .bind(&body.title)
    .bind(&body.description)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "external_key": body.external_key, "title": body.title })),
    ))
}

async fn get_requirement(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, String, String)> = sqlx::query_as(
        r#"SELECT id, project_id, external_key, title, description FROM requirements WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, external_key, title, description)) = row else {
        return Err(AppError::NotFound);
    };
    let case_ids: Vec<(Uuid,)> =
        sqlx::query_as("SELECT case_id FROM requirement_cases WHERE requirement_id = $1")
            .bind(id)
            .fetch_all(&state.db)
            .await?;
    Ok(Json(json!({
        "id": id, "project_id": project_id, "external_key": external_key,
        "title": title, "description": description,
        "case_ids": case_ids.into_iter().map(|(c,)| c).collect::<Vec<_>>()
    })))
}

async fn update_requirement(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<Json<Value>> {
    user.require("requirements.manage")?;
    let n = sqlx::query(
        r#"UPDATE requirements SET external_key = $2, title = $3, description = $4, parent_id = $5 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.external_key)
    .bind(&body.title)
    .bind(&body.description)
    .bind(body.parent_id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_requirement(State(state), user, Path(id)).await
}

async fn delete_requirement(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("requirements.manage")?;
    let n = sqlx::query("DELETE FROM requirements WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct LinkCases {
    case_ids: Vec<Uuid>,
}

async fn link_requirement_cases(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<LinkCases>,
) -> AppResult<Json<Value>> {
    user.require("requirements.manage")?;
    for case_id in &body.case_ids {
        sqlx::query(
            r#"INSERT INTO requirement_cases (requirement_id, case_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
        )
        .bind(id)
        .bind(case_id)
        .execute(&state.db)
        .await?;
    }
    Ok(Json(json!({ "linked": body.case_ids.len() })))
}

#[derive(Debug, Deserialize)]
struct UnlinkCaseQuery {
    case_id: Uuid,
}

async fn unlink_requirement_case(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Query(q): Query<UnlinkCaseQuery>,
) -> AppResult<StatusCode> {
    user.require("requirements.manage")?;
    sqlx::query("DELETE FROM requirement_cases WHERE requirement_id = $1 AND case_id = $2")
        .bind(id)
        .bind(q.case_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}


