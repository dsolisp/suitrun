use super::prelude::*;
use crate::auth::{CasesEdit, CasesView};
use chrono::{DateTime, Utc};

use super::clamp_limit;

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateCase {
    pub folder_id: Uuid,
    pub title: String,
    #[serde(default = "default_priority")]
    pub priority: String,
    #[serde(default = "default_case_type")]
    pub case_type: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub preconditions: String,
    #[serde(default)]
    pub steps: Vec<CaseStepInput>,
}

fn default_priority() -> String {
    "medium".into()
}
fn default_case_type() -> String {
    "functional".into()
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CaseStepInput {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub expected: String,
    pub shared_step_id: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct CaseStep {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub position: i32,
    pub action: String,
    pub expected: String,
    pub shared_step_id: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Case {
    pub id: Uuid,
    pub project_id: Uuid,
    pub folder_id: Uuid,
    pub external_key: String,
    pub title: String,
    pub priority: String,
    pub case_type: String,
    pub current_version: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preconditions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(skip)]
    pub steps: Option<Vec<CaseStep>>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CaseCreated {
    pub id: Uuid,
    pub external_key: String,
    pub title: String,
    pub project_id: Uuid,
    pub current_version: i32,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct CaseVersion {
    pub id: Uuid,
    pub version: i32,
    pub summary: String,
    pub preconditions: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct CaseVersionCreated {
    pub id: Uuid,
    pub version: i32,
    pub case_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct SharedStep {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub content: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct SharedStepCreated {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
}

#[derive(Debug, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct ListCasesQuery {
    pub folder_id: Option<Uuid>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub(crate) async fn cases_list(
    state: &AppState,
    project_id: Uuid,
    q: ListCasesQuery,
) -> AppResult<Page<Case>> {
    let limit = clamp_limit(q.limit.unwrap_or(50));
    let offset = q.offset.unwrap_or(0).max(0);
    let items = if let Some(folder_id) = q.folder_id {
        sqlx::query_as(
            r#"SELECT id, project_id, folder_id, external_key, title, priority, case_type, current_version, updated_at, NULL::text[] AS tags, NULL::text AS summary, NULL::text AS preconditions FROM cases WHERE project_id = $1 AND folder_id = $2 ORDER BY external_key LIMIT $3 OFFSET $4"#,
        )
        .bind(project_id)
        .bind(folder_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_as(
            r#"SELECT id, project_id, folder_id, external_key, title, priority, case_type, current_version, updated_at, NULL::text[] AS tags, NULL::text AS summary, NULL::text AS preconditions FROM cases WHERE project_id = $1 ORDER BY external_key LIMIT $2 OFFSET $3"#,
        )
        .bind(project_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?
    };
    let total: i64 = if let Some(folder_id) = q.folder_id {
        sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1 AND folder_id = $2")
            .bind(project_id)
            .bind(folder_id)
            .fetch_one(&state.db)
            .await?
    } else {
        sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1")
            .bind(project_id)
            .fetch_one(&state.db)
            .await?
    };
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/cases", tag = "cases", security(("bearer" = [])), params( ("project_id" = Uuid, Path, description = "Project id"), ("limit" = Option<i64>, Query, description = "Page size (max 200)"), ("offset" = Option<i64>, Query, description = "Offset"), ("folder_id" = Option<Uuid>, Query, description = "Folder filter") ),
    responses((status = 200, description = "Paginated cases", body = Page<Case>)))]
pub(crate) async fn list_cases(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListCasesQuery>,
) -> AppResult<Json<Page<Case>>> {
    Ok(Json(cases_list(&state, project_id, q).await?))
}

pub(crate) async fn insert_case(
    state: &AppState,
    user_id: Uuid,
    project_id: Uuid,
    body: &CreateCase,
) -> AppResult<CaseCreated> {
    let mut tx = state.db.begin().await?;
    let counter: i64 = sqlx::query_scalar(
        r#"UPDATE projects SET case_counter = case_counter + 1, updated_at = now() WHERE id = $1 RETURNING case_counter"#,
    )
    .bind(project_id)
    .fetch_one(&mut *tx)
    .await?;
    let project_key: String = sqlx::query_scalar("SELECT key FROM projects WHERE id = $1")
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
    let external_key = format!("{project_key}-{counter}");
    let case_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO cases (project_id, folder_id, external_key, title, priority, case_type, tags, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id"#,
    )
    .bind(project_id)
    .bind(body.folder_id)
    .bind(&external_key)
    .bind(&body.title)
    .bind(&body.priority)
    .bind(&body.case_type)
    .bind(&body.tags)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO case_versions (case_id, version, summary, preconditions, created_by) VALUES ($1, 1, $2, $3, $4) RETURNING id"#,
    )
    .bind(case_id)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id) VALUES ($1, $2, $3, $4, $5)"#,
        )
        .bind(version_id)
        .bind(i as i32)
        .bind(&step.action)
        .bind(&step.expected)
        .bind(step.shared_step_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(CaseCreated {
        id: case_id,
        external_key,
        title: body.title.clone(),
        project_id,
        current_version: 1,
    })
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/cases", tag = "cases", security(("bearer" = [])), params(("project_id" = Uuid, Path, description = "Project id")), request_body = CreateCase,
    responses((status = 201, description = "Created", body = CaseCreated)))]
pub(crate) async fn create_case(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateCase>,
) -> AppResult<(StatusCode, Json<CaseCreated>)> {
    Ok((
        StatusCode::CREATED,
        Json(insert_case(&state, user.id, project_id, &body).await?),
    ))
}

async fn load_case(state: &AppState, id: Uuid) -> AppResult<Case> {
    let mut case: Case = sqlx::query_as(
        r#"
        SELECT c.id, c.project_id, c.folder_id, c.external_key, c.title, c.priority, c.case_type, c.current_version,
               NULL::timestamptz AS updated_at, c.tags, COALESCE(cv.summary, '') AS summary, COALESCE(cv.preconditions, '') AS preconditions
        FROM cases c
        LEFT JOIN case_versions cv ON cv.case_id = c.id AND cv.version = c.current_version
        WHERE c.id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound)?;
    case.steps = Some(
        sqlx::query_as(
            r#"SELECT NULL::uuid AS id, cs.position, cs.action, cs.expected, cs.shared_step_id FROM case_steps cs JOIN case_versions cv ON cv.id = cs.case_version_id WHERE cv.case_id = $1 AND cv.version = $2 ORDER BY cs.position"#,
        )
        .bind(case.id)
        .bind(case.current_version)
        .fetch_all(&state.db)
        .await?,
    );
    Ok(case)
}

#[utoipa::path(get, path = "/api/v1/cases/{id}", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Case id")),
    responses((status = 200, description = "Case detail", body = Case)))]
pub(crate) async fn get_case(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Case>> {
    Ok(Json(load_case(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateCase {
    pub title: Option<String>,
    pub folder_id: Option<Uuid>,
    pub priority: Option<String>,
    pub case_type: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[utoipa::path(put, path = "/api/v1/cases/{id}", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = UpdateCase,
    responses((status = 200, description = "Updated", body = Case)))]
pub(crate) async fn update_case(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCase>,
) -> AppResult<Json<Case>> {
    ensure_affected(
        sqlx::query(
            r#"UPDATE cases SET title = COALESCE($2, title), folder_id = COALESCE($3, folder_id), priority = COALESCE($4, priority), case_type = COALESCE($5, case_type), tags = COALESCE($6, tags), updated_at = now() WHERE id = $1"#,
        )
        .bind(id)
        .bind(body.title.as_deref())
        .bind(body.folder_id)
        .bind(body.priority.as_deref())
        .bind(body.case_type.as_deref())
        .bind(body.tags.as_ref())
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(load_case(&state, id).await?))
}

#[utoipa::path(delete, path = "/api/v1/cases/{id}", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_case(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    delete_id(&state.db, "DELETE FROM cases WHERE id = $1", id).await
}

#[utoipa::path(get, path = "/api/v1/cases/{id}/versions", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Versions", body = Vec<CaseVersion>)))]
pub(crate) async fn list_case_versions(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<CaseVersion>>> {
    Ok(Json(list_scoped(&state.db, r#"SELECT id, version, summary, preconditions, created_at FROM case_versions WHERE case_id = $1 ORDER BY version DESC"#, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateCaseVersion {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub preconditions: String,
    #[serde(default)]
    pub steps: Vec<CaseStepInput>,
}

async fn insert_case_version(
    state: &AppState,
    user_id: Uuid,
    id: Uuid,
    body: CreateCaseVersion,
) -> AppResult<CaseVersionCreated> {
    let mut tx = state.db.begin().await?;
    let next: i32 = sqlx::query_scalar(
        r#"UPDATE cases SET current_version = current_version + 1, updated_at = now() WHERE id = $1 RETURNING current_version"#,
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => AppError::NotFound,
        other => AppError::from(other),
    })?;
    let row: CaseVersionCreated = sqlx::query_as(
        r#"INSERT INTO case_versions (case_id, version, summary, preconditions, created_by) VALUES ($1, $2, $3, $4, $5) RETURNING id, version, case_id"#,
    )
    .bind(id)
    .bind(next)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id) VALUES ($1,$2,$3,$4,$5)"#,
        )
        .bind(row.id)
        .bind(i as i32)
        .bind(&step.action)
        .bind(&step.expected)
        .bind(step.shared_step_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(row)
}

#[utoipa::path(post, path = "/api/v1/cases/{id}/versions", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreateCaseVersion,
    responses((status = 201, description = "Created", body = CaseVersionCreated)))]
pub(crate) async fn create_case_version(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateCaseVersion>,
) -> AppResult<(StatusCode, Json<CaseVersionCreated>)> {
    Ok((
        StatusCode::CREATED,
        Json(insert_case_version(&state, user.id, id, body).await?),
    ))
}

#[utoipa::path(get, path = "/api/v1/cases/{id}/steps", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Steps", body = Vec<CaseStep>)))]
pub(crate) async fn list_case_steps(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<CaseStep>>> {
    let version_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT cv.id FROM case_versions cv JOIN cases c ON c.id = cv.case_id AND c.current_version = cv.version WHERE c.id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(version_id) = version_id else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        sqlx::query_as(
            r#"SELECT id, position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position"#,
        )
        .bind(version_id)
        .fetch_all(&state.db)
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/cases/{id}/steps", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Case id")), request_body = Vec<CaseStepInput>,
    responses((status = 200, description = "Steps replaced", body = CaseVersionCreated)))]
pub(crate) async fn replace_case_steps(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<Vec<CaseStepInput>>,
) -> AppResult<Json<CaseVersionCreated>> {
    Ok(Json(
        insert_case_version(
            &state,
            user.id,
            id,
            CreateCaseVersion {
                summary: String::new(),
                preconditions: String::new(),
                steps: body,
            },
        )
        .await?,
    ))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateSharedStep {
    pub name: String,
    #[serde(default)]
    pub content: Value,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/shared-steps", tag = "shared-steps", security(("bearer" = [])), params(("project_id" = Uuid, Path)),
    responses((status = 200, description = "Shared steps", body = Vec<SharedStep>)))]
pub(crate) async fn list_shared_steps(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Vec<SharedStep>>> {
    Ok(Json(list_scoped(&state.db, r#"SELECT id, project_id, name, content, updated_at FROM shared_steps WHERE project_id = $1 ORDER BY name"#, project_id).await?))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/shared-steps", tag = "shared-steps", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateSharedStep,
    responses((status = 201, description = "Created", body = SharedStepCreated)))]
pub(crate) async fn create_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<(StatusCode, Json<SharedStepCreated>)> {
    let content = if body.content.is_null() {
        json!([])
    } else {
        body.content
    };
    let row = sqlx::query_as(
        r#"INSERT INTO shared_steps (project_id, name, content) VALUES ($1, $2, $3) RETURNING id, name, project_id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .bind(&content)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn load_shared_step(state: &AppState, id: Uuid) -> AppResult<SharedStep> {
    fetch_one(
        &state.db,
        r#"SELECT id, project_id, name, content, NULL::timestamptz AS updated_at FROM shared_steps WHERE id = $1"#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/shared-steps/{id}", tag = "shared-steps", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Shared step", body = SharedStep)))]
pub(crate) async fn get_shared_step(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<SharedStep>> {
    Ok(Json(load_shared_step(&state, id).await?))
}

#[utoipa::path(put, path = "/api/v1/shared-steps/{id}", tag = "shared-steps", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreateSharedStep,
    responses((status = 200, description = "Updated", body = SharedStep)))]
pub(crate) async fn update_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<Json<SharedStep>> {
    ensure_affected(
        sqlx::query(
            r#"UPDATE shared_steps SET name = $2, content = $3, updated_at = now() WHERE id = $1"#,
        )
        .bind(id)
        .bind(&body.name)
        .bind(&body.content)
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(load_shared_step(&state, id).await?))
}

#[utoipa::path(delete, path = "/api/v1/shared-steps/{id}", tag = "shared-steps", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    delete_id(&state.db, "DELETE FROM shared_steps WHERE id = $1", id).await
}
