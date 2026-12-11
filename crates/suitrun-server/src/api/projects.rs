use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, ProjectManage};
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateProject {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Project {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub case_counter: i64,
    pub quarantine_policy_enabled: bool,
    /// `owner/name` for one-click GitHub issues; null/absent disables the UI button.
    pub github_repo: Option<String>,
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

pub(crate) async fn projects_list(
    state: &AppState,
    q: ListQuery,
    bound_project_id: Option<Uuid>,
) -> AppResult<Page<Project>> {
    let (limit, offset) = q.bounds();
    let items: Vec<Project> = sqlx::query_as(
        r#"
        SELECT id, key, name, description, case_counter, quarantine_policy_enabled,
               github_repo, created_at
        FROM projects
        WHERE ($1::uuid IS NULL OR id = $1)
        ORDER BY name
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(bound_project_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM projects WHERE ($1::uuid IS NULL OR id = $1)")
            .bind(bound_project_id)
            .fetch_one(&state.db)
            .await?;
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

#[utoipa::path(get, path = "/api/v1/projects", tag = "projects", security(("bearer" = [])), params(ListQuery),
    responses((status = 200, description = "Project list", body = Page<Project>)))]
pub(crate) async fn list_projects(
    State(state): State<AppState>,
    user: CasesView,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Project>>> {
    Ok(Json(projects_list(&state, q, user.token_project_id).await?))
}

#[utoipa::path(post, path = "/api/v1/projects", tag = "projects", security(("bearer" = [])), request_body = CreateProject,
    responses((status = 201, description = "Created", body = ProjectCreated)))]
pub(crate) async fn create_project(
    State(state): State<AppState>,
    user: ProjectManage,
    Json(body): Json<CreateProject>,
) -> AppResult<(StatusCode, Json<ProjectCreated>)> {
    user.require_unbound()?;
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

pub(crate) async fn load_project(state: &AppState, id: Uuid) -> AppResult<Project> {
    fetch_one(
        &state.db,
        r#"SELECT id, key, name, description, case_counter, quarantine_policy_enabled,
                  github_repo, NULL::timestamptz AS created_at
           FROM projects WHERE id = $1"#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/projects/{id}", tag = "projects", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Project", body = Project)))]
pub(crate) async fn get_project(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Project>> {
    user.require_project(id)?;
    Ok(Json(load_project(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateProject {
    pub name: Option<String>,
    pub description: Option<String>,
    pub defect_url_template: Option<String>,
    pub quarantine_policy_enabled: Option<bool>,
    pub github_repo: Option<String>,
}

#[utoipa::path(put, path = "/api/v1/projects/{id}", tag = "projects", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = UpdateProject,
    responses((status = 200, description = "Updated", body = Project)))]
pub(crate) async fn update_project(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateProject>,
) -> AppResult<Json<Project>> {
    user.require_project(id)?;
    // Three-state: omit → keep; `""` → NULL; otherwise normalize owner/name.
    let (set_github_repo, github_repo_val) = match body.github_repo.as_deref() {
        None => (false, None),
        Some("") => (true, None),
        Some(raw) => {
            let (owner, name) = crate::github::parse_repo(raw)?;
            (true, Some(format!("{owner}/{name}")))
        }
    };
    ensure_affected(
        sqlx::query(
            r#"UPDATE projects SET
                name = COALESCE($2, name),
                description = COALESCE($3, description),
                defect_url_template = COALESCE($4, defect_url_template),
                quarantine_policy_enabled = COALESCE($5, quarantine_policy_enabled),
                github_repo = CASE WHEN $6 THEN $7 ELSE github_repo END,
                updated_at = now()
             WHERE id = $1"#,
        )
        .bind(id)
        .bind(body.name.as_deref())
        .bind(body.description.as_deref())
        .bind(body.defect_url_template.as_deref())
        .bind(body.quarantine_policy_enabled)
        .bind(set_github_repo)
        .bind(github_repo_val.as_deref())
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(load_project(&state, id).await?))
}

#[utoipa::path(delete, path = "/api/v1/projects/{id}", tag = "projects", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_project(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_project(id)?;
    let status = delete_id(&state.db, "DELETE FROM projects WHERE id = $1", id).await?;
    crate::purge::remove_project_attachment_dir(&state.config.attachment_dir, id).await;
    Ok(status)
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateFolder {
    pub name: String,
    pub parent_id: Option<Uuid>,
    #[serde(default)]
    pub position: i32,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/folders", tag = "folders", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Folders", body = Page<Folder>)))]
pub(crate) async fn list_folders(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Folder>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, parent_id, name, position, project_id FROM folders WHERE project_id = $1 ORDER BY position, name LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM folders WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/folders", tag = "folders", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateFolder,
    responses((status = 201, description = "Created", body = FolderCreated)))]
pub(crate) async fn create_folder(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateFolder>,
) -> AppResult<(StatusCode, Json<FolderCreated>)> {
    user.require_project(project_id)?;
    if let Some(parent_id) = body.parent_id {
        ensure_in_project(&state.db, Owned::Folder, parent_id, project_id).await?;
    }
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

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateFolder {
    pub name: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: Option<i32>,
}

#[utoipa::path(put, path = "/api/v1/folders/{id}", tag = "folders", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = UpdateFolder,
    responses((status = 200, description = "Updated", body = IdUpdated)))]
pub(crate) async fn update_folder(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateFolder>,
) -> AppResult<Json<IdUpdated>> {
    let project_id = user.require_owned(&state.db, Owned::Folder, id).await?;
    if let Some(parent_id) = body.parent_id {
        ensure_in_project(&state.db, Owned::Folder, parent_id, project_id).await?;
    }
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

#[utoipa::path(delete, path = "/api/v1/folders/{id}", tag = "folders", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_folder(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::Folder, id).await?;
    delete_id(&state.db, "DELETE FROM folders WHERE id = $1", id).await
}
