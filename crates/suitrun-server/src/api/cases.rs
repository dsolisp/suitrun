use super::prelude::*;
use crate::auth::{CasesEdit, CasesView};
use chrono::{DateTime, Utc};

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

#[derive(Debug, Deserialize, utoipa::IntoParams, utoipa::ToSchema, schemars::JsonSchema)]
#[into_params(parameter_in = Query)]
pub struct ListCasesQuery {
    pub folder_id: Option<Uuid>,
    /// Substring match on title or external_key (case-insensitive).
    pub q: Option<String>,
    #[serde(default = "super::default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

const CASES_WHERE: &str = r#"
    project_id = $1
    AND ($2::uuid IS NULL OR folder_id = $2)
    AND ($3::text IS NULL OR title ILIKE '%' || $3 || '%' OR external_key ILIKE '%' || $3 || '%')
"#;

pub(crate) async fn cases_list(
    state: &AppState,
    project_id: Uuid,
    q: ListCasesQuery,
) -> AppResult<Page<Case>> {
    let (limit, offset) = ListQuery {
        limit: q.limit,
        offset: q.offset,
    }
    .bounds();
    let text = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let items = sqlx::query_as(&format!(
        r#"
        SELECT id, project_id, folder_id, external_key, title, priority, case_type, current_version,
               updated_at, NULL::text[] AS tags, NULL::text AS summary, NULL::text AS preconditions
        FROM cases
        WHERE {CASES_WHERE}
        ORDER BY external_key
        LIMIT $4 OFFSET $5
        "#
    ))
    .bind(project_id)
    .bind(q.folder_id)
    .bind(text)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM cases WHERE {CASES_WHERE}"))
        .bind(project_id)
        .bind(q.folder_id)
        .bind(text)
        .fetch_one(&state.db)
        .await?;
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
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListCasesQuery>,
) -> AppResult<Json<Page<Case>>> {
    user.require_project(project_id)?;
    Ok(Json(cases_list(&state, project_id, q).await?))
}

async fn ensure_step_shared_ids(
    db: &sqlx::PgPool,
    project_id: Uuid,
    steps: &[CaseStepInput],
) -> AppResult<()> {
    let mut ids: Vec<Uuid> = steps.iter().filter_map(|s| s.shared_step_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let matched: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM shared_steps WHERE id = ANY($1) AND project_id = $2",
    )
    .bind(&ids)
    .bind(project_id)
    .fetch_one(db)
    .await?;
    if matched as usize != ids.len() {
        return Err(AppError::BadRequest(format!(
            "{:?} not found in project",
            Owned::SharedStep
        )));
    }
    Ok(())
}

async fn insert_steps<'e, E>(
    exec: E,
    case_version_id: Uuid,
    steps: &[CaseStepInput],
) -> AppResult<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    if steps.is_empty() {
        return Ok(());
    }
    let positions: Vec<i32> = (0..steps.len() as i32).collect();
    let actions: Vec<&str> = steps.iter().map(|s| s.action.as_str()).collect();
    let expecteds: Vec<&str> = steps.iter().map(|s| s.expected.as_str()).collect();
    let shared: Vec<Option<Uuid>> = steps.iter().map(|s| s.shared_step_id).collect();
    sqlx::query(
        r#"
        INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id)
        SELECT $1, u.position, u.action, u.expected, u.shared_step_id
        FROM UNNEST($2::int[], $3::text[], $4::text[], $5::uuid[])
          AS u(position, action, expected, shared_step_id)
        "#,
    )
    .bind(case_version_id)
    .bind(&positions)
    .bind(&actions)
    .bind(&expecteds)
    .bind(&shared)
    .execute(exec)
    .await?;
    Ok(())
}

pub(crate) async fn insert_case(
    state: &AppState,
    user_id: Uuid,
    project_id: Uuid,
    body: &CreateCase,
) -> AppResult<CaseCreated> {
    ensure_in_project(&state.db, Owned::Folder, body.folder_id, project_id).await?;
    ensure_step_shared_ids(&state.db, project_id, &body.steps).await?;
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
    insert_steps(&mut *tx, version_id, &body.steps).await?;
    tx.commit().await?;
    if let Err(e) = crate::jobs::enqueue_case_embed(&state.db, &state.config.ai, case_id).await {
        tracing::warn!(%case_id, error = %e, "enqueue case_embed failed");
    }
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
    user.require_project(project_id)?;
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
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Case>> {
    let case = load_case(&state, id).await?;
    user.require_project(case.project_id)?;
    Ok(Json(case))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CaseHistoryQuery {
    #[serde(default = "super::default_limit")]
    pub limit: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct CaseHistoryItem {
    pub id: Uuid,
    pub status: String,
    pub elapsed_ms: Option<i32>,
    pub commit_sha: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CaseHistory {
    pub case_id: Uuid,
    pub items: Vec<CaseHistoryItem>,
    /// Passed / total over the returned window (0 when empty).
    pub pass_rate: f64,
    /// Median `elapsed_ms` over non-null values in the window.
    pub p50_elapsed_ms: Option<i32>,
    pub limit: i64,
}

fn p50_elapsed(values: &[i32]) -> Option<i32> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        ((i64::from(sorted[mid - 1]) + i64::from(sorted[mid])) / 2) as i32
    })
}

#[utoipa::path(get, path = "/api/v1/cases/{id}/history", tag = "reports", security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Case id"), CaseHistoryQuery),
    responses((status = 200, description = "Recent results with pass rate and p50 duration", body = CaseHistory)))]
pub(crate) async fn case_history(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<CaseHistoryQuery>,
) -> AppResult<Json<CaseHistory>> {
    user.require_owned(&state.db, Owned::Case, id).await?;
    let limit = super::clamp_limit(q.limit);
    let items: Vec<CaseHistoryItem> = sqlx::query_as(
        r#"
        SELECT r.id, r.status, r.elapsed_ms, r.commit_sha, r.created_at
        FROM results r
        JOIN tests t ON t.id = r.test_id
        WHERE t.case_id = $1
        ORDER BY r.created_at DESC
        LIMIT $2
        "#,
    )
    .bind(id)
    .bind(limit)
    .fetch_all(&state.db)
    .await?;
    let total = items.len() as f64;
    let passed = items.iter().filter(|i| i.status == "passed").count() as f64;
    let elapsed: Vec<i32> = items.iter().filter_map(|i| i.elapsed_ms).collect();
    Ok(Json(CaseHistory {
        case_id: id,
        pass_rate: if total == 0.0 { 0.0 } else { passed / total },
        p50_elapsed_ms: p50_elapsed(&elapsed),
        items,
        limit,
    }))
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
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCase>,
) -> AppResult<Json<Case>> {
    let project_id = user.require_owned(&state.db, Owned::Case, id).await?;
    if let Some(folder_id) = body.folder_id {
        ensure_in_project(&state.db, Owned::Folder, folder_id, project_id).await?;
    }
    let mut tx = state.db.begin().await?;
    let old_title: String = sqlx::query_scalar("SELECT title FROM cases WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let title_changed = body
        .title
        .as_ref()
        .is_some_and(|new_title| old_title != *new_title);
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
        .execute(&mut *tx)
        .await?
        .rows_affected(),
    )?;
    tx.commit().await?;
    if title_changed {
        if let Err(e) = crate::jobs::enqueue_case_embed(&state.db, &state.config.ai, id).await {
            tracing::warn!(case_id = %id, error = %e, "enqueue case_embed failed");
        }
    }
    Ok(Json(load_case(&state, id).await?))
}

#[utoipa::path(delete, path = "/api/v1/cases/{id}", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_case(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::Case, id).await?;
    delete_id(&state.db, "DELETE FROM cases WHERE id = $1", id).await
}

#[utoipa::path(get, path = "/api/v1/cases/{id}/versions", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Versions", body = Page<CaseVersion>)))]
pub(crate) async fn list_case_versions(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<CaseVersion>>> {
    user.require_owned(&state.db, Owned::Case, id).await?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, version, summary, preconditions, created_at FROM case_versions WHERE case_id = $1 ORDER BY version DESC LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM case_versions WHERE case_id = $1",
            id,
            q,
        )
        .await?,
    ))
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
    project_id: Uuid,
    body: CreateCaseVersion,
) -> AppResult<CaseVersionCreated> {
    ensure_step_shared_ids(&state.db, project_id, &body.steps).await?;
    let mut tx = state.db.begin().await?;
    // Lock first, then read summary in a separate statement. A single
    // `FOR UPDATE OF c` + JOIN can resume after a wait on a stale snapshot of
    // `case_versions`, missing a peer-committed version and spuriously enqueueing.
    let current_version: i32 =
        sqlx::query_scalar("SELECT current_version FROM cases WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| match e {
                sqlx::Error::RowNotFound => AppError::NotFound,
                other => AppError::from(other),
            })?;
    let old_summary: String = sqlx::query_scalar(
        r#"
        SELECT COALESCE(summary, '') FROM case_versions
        WHERE case_id = $1 AND version = $2
        "#,
    )
    .bind(id)
    .bind(current_version)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or_default();
    let summary_changed = old_summary != body.summary;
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
    insert_steps(&mut *tx, row.id, &body.steps).await?;
    tx.commit().await?;
    if summary_changed {
        if let Err(e) = crate::jobs::enqueue_case_embed(&state.db, &state.config.ai, id).await {
            tracing::warn!(case_id = %id, error = %e, "enqueue case_embed failed");
        }
    }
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
    let project_id = user.require_owned(&state.db, Owned::Case, id).await?;
    Ok((
        StatusCode::CREATED,
        Json(insert_case_version(&state, user.id, id, project_id, body).await?),
    ))
}

#[utoipa::path(get, path = "/api/v1/cases/{id}/steps", tag = "cases", security(("bearer" = [])), params(("id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Steps", body = Page<CaseStep>)))]
pub(crate) async fn list_case_steps(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<CaseStep>>> {
    user.require_owned(&state.db, Owned::Case, id).await?;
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
        list_scoped_page(
            &state.db,
            r#"SELECT id, position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM case_steps WHERE case_version_id = $1",
            version_id,
            q,
        )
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
    let project_id = user.require_owned(&state.db, Owned::Case, id).await?;
    Ok(Json(
        insert_case_version(
            &state,
            user.id,
            id,
            project_id,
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

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/shared-steps", tag = "shared-steps", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Shared steps", body = Page<SharedStep>)))]
pub(crate) async fn list_shared_steps(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<SharedStep>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, project_id, name, content, updated_at FROM shared_steps WHERE project_id = $1 ORDER BY name LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM shared_steps WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/shared-steps", tag = "shared-steps", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateSharedStep,
    responses((status = 201, description = "Created", body = SharedStepCreated)))]
pub(crate) async fn create_shared_step(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<(StatusCode, Json<SharedStepCreated>)> {
    user.require_project(project_id)?;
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
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<SharedStep>> {
    user.require_owned(&state.db, Owned::SharedStep, id).await?;
    Ok(Json(load_shared_step(&state, id).await?))
}

#[utoipa::path(put, path = "/api/v1/shared-steps/{id}", tag = "shared-steps", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreateSharedStep,
    responses((status = 200, description = "Updated", body = SharedStep)))]
pub(crate) async fn update_shared_step(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<Json<SharedStep>> {
    user.require_owned(&state.db, Owned::SharedStep, id).await?;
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
    user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::SharedStep, id).await?;
    delete_id(&state.db, "DELETE FROM shared_steps WHERE id = $1", id).await
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct RecommendRequest {
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub run_id: Option<Uuid>,
    /// Optional short natural-language diff summary (AI on only; ignored when AI is off).
    /// Server trims, redacts secrets/tokens, and caps at 2000 characters before embedding.
    #[serde(default)]
    pub diff_summary: Option<String>,
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/recommend", tag = "ai", security(("bearer" = [])),
    params(("project_id" = Uuid, Path)), request_body = RecommendRequest,
    responses((status = 200, description = "Shadow-mode ranked cases", body = crate::recommend::RecommendResult)))]
pub(crate) async fn recommend_cases(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Json(body): Json<RecommendRequest>,
) -> AppResult<Json<crate::recommend::RecommendResult>> {
    user.require_project(project_id)?;
    Ok(Json(
        crate::recommend::recommend(
            &state,
            project_id,
            &body.changed_files,
            body.run_id,
            body.diff_summary.as_deref(),
        )
        .await?,
    ))
}
