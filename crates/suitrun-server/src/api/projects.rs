use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, ProjectManage};
use chrono::Utc;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct CreateProject {
    key: String,
    name: String,
    #[serde(default)]
    description: String,
}

pub(crate) async fn projects_list(state: &AppState) -> AppResult<Value> {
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

pub(crate) async fn list_projects(
    State(state): State<AppState>,
    _user: CasesView,
) -> AppResult<Json<Value>> {
    Ok(Json(projects_list(&state).await?))
}

pub(crate) async fn create_project(
    State(state): State<AppState>,
    _user: ProjectManage,
    Json(body): Json<CreateProject>,
) -> AppResult<(StatusCode, Json<Value>)> {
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

async fn project_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, String, String, String, i64)> = sqlx::query_as(
        r#"SELECT id, key, name, description, case_counter FROM projects WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, key, name, description, case_counter)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(
        json!({ "id": id, "key": key, "name": name, "description": description, "case_counter": case_counter }),
    )
}

pub(crate) async fn get_project(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(project_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateProject {
    name: Option<String>,
    description: Option<String>,
    defect_url_template: Option<String>,
}

pub(crate) async fn update_project(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateProject>,
) -> AppResult<Json<Value>> {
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
    Ok(Json(project_json(&state, id).await?))
}

pub(crate) async fn delete_project(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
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

#[derive(Debug, Deserialize)]
pub(crate) struct CreateFolder {
    name: String,
    parent_id: Option<Uuid>,
    #[serde(default)]
    position: i32,
}

pub(crate) async fn list_folders(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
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

pub(crate) async fn create_folder(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateFolder>,
) -> AppResult<(StatusCode, Json<Value>)> {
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
pub(crate) struct UpdateFolder {
    name: Option<String>,
    parent_id: Option<Uuid>,
    position: Option<i32>,
}

pub(crate) async fn update_folder(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateFolder>,
) -> AppResult<Json<Value>> {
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

pub(crate) async fn delete_folder(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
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
