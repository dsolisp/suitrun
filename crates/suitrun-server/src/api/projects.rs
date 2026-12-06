use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, ProjectManage};
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub(crate) struct CreateProject {
    key: String,
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Project {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub case_counter: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ProjectCreated {
    pub id: Uuid,
    pub key: String,
    pub name: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Folder {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub name: String,
    pub position: i32,
    pub project_id: Uuid,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FolderCreated {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub parent_id: Option<Uuid>,
}

pub(crate) async fn projects_list(state: &AppState) -> AppResult<Vec<Project>> {
    Ok(sqlx::query_as(
        r#"SELECT id, key, name, description, case_counter, created_at FROM projects ORDER BY name"#,
    )
    .fetch_all(&state.db)
    .await?)
}

pub(crate) async fn list_projects(
    State(state): State<AppState>,
    _user: CasesView,
) -> AppResult<Json<Vec<Project>>> {
    Ok(Json(projects_list(&state).await?))
}

pub(crate) async fn create_project(
    State(state): State<AppState>,
    _user: ProjectManage,
    Json(body): Json<CreateProject>,
) -> AppResult<(StatusCode, Json<ProjectCreated>)> {
    let row: ProjectCreated = sqlx::query_as(
        r#"INSERT INTO projects (key, name, description) VALUES ($1, $2, $3) RETURNING id, key, name"#,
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
    sqlx::query(
        r#"INSERT INTO folders (project_id, parent_id, name, position) VALUES ($1, NULL, 'Root', 0)"#,
    )
    .bind(row.id)
    .execute(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn load_project(state: &AppState, id: Uuid) -> AppResult<Project> {
    fetch_one(
        &state.db,
        r#"SELECT id, key, name, description, case_counter, NULL::timestamptz AS created_at FROM projects WHERE id = $1"#,
        id,
    )
    .await
}

pub(crate) async fn get_project(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Project>> {
    Ok(Json(load_project(&state, id).await?))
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
) -> AppResult<Json<Project>> {
    ensure_affected(
        sqlx::query(
            r#"UPDATE projects SET name = COALESCE($2, name), description = COALESCE($3, description), defect_url_template = COALESCE($4, defect_url_template), updated_at = now() WHERE id = $1"#,
        )
        .bind(id)
        .bind(body.name.as_deref())
        .bind(body.description.as_deref())
        .bind(body.defect_url_template.as_deref())
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(load_project(&state, id).await?))
}

pub(crate) async fn delete_project(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    delete_id(&state.db, "DELETE FROM projects WHERE id = $1", id).await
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
) -> AppResult<Json<Vec<Folder>>> {
    Ok(Json(list_scoped(&state.db, r#"SELECT id, parent_id, name, position, project_id FROM folders WHERE project_id = $1 ORDER BY position, name"#, project_id).await?))
}

pub(crate) async fn create_folder(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateFolder>,
) -> AppResult<(StatusCode, Json<FolderCreated>)> {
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
        Json(FolderCreated {
            id,
            project_id,
            name: body.name,
            parent_id: body.parent_id,
        }),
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
) -> AppResult<Json<IdUpdated>> {
    ensure_affected(
        sqlx::query(
            r#"UPDATE folders SET name = COALESCE($2, name), parent_id = COALESCE($3, parent_id), position = COALESCE($4, position) WHERE id = $1"#,
        )
        .bind(id)
        .bind(body.name.as_deref())
        .bind(body.parent_id)
        .bind(body.position)
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(IdUpdated { id, updated: true }))
}

pub(crate) async fn delete_folder(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    delete_id(&state.db, "DELETE FROM folders WHERE id = $1", id).await
}
