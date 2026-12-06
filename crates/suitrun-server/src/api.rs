use std::convert::Infallible;
use std::path::PathBuf;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        Response,
    },
    routing::{get, post, put},
    Json, Router,
};
use chrono::{Duration as ChronoDuration, NaiveDate, Utc};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::{
    auth::{create_api_token, list_api_tokens, login, revoke_api_token, AuthUser, LoginRequest},
    error::{AppError, AppResult},
    imports::{imported_case_to_json, parse_testlink_xml, parse_testrail_csv},
    jobs,
    state::{AppState, RunEvent},
    webhooks::{ping_webhook, spawn_deliver_event},
};

/// HTTP API used by tests (login is not rate-limited).
pub fn router() -> Router<AppState> {
    routes().route("/auth/login", post(auth_login))
}

/// Production API: login is rate-limited per client IP (`tower_governor`).
pub fn serve_router() -> Router<AppState> {
    use std::sync::Arc;
    use tower_governor::{
        governor::GovernorConfigBuilder, key_extractor::SmartIpKeyExtractor, GovernorLayer,
    };

    let limiter = Arc::new(
        GovernorConfigBuilder::default()
            .key_extractor(SmartIpKeyExtractor)
            .per_second(1)
            .burst_size(5)
            .finish()
            .expect("login rate limit"),
    );
    routes().route(
        "/auth/login",
        post(auth_login).layer(GovernorLayer::new(limiter)),
    )
}

fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/auth/me", get(auth_me))
        .route("/auth/tokens", get(list_api_tokens).post(create_api_token))
        .route("/auth/tokens/{id}", axum::routing::delete(revoke_api_token))
        // Projects
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project).put(update_project).delete(delete_project),
        )
        // Folders
        .route(
            "/projects/{project_id}/folders",
            get(list_folders).post(create_folder),
        )
        .route("/folders/{id}", put(update_folder).delete(delete_folder))
        // Cases
        .route(
            "/projects/{project_id}/cases",
            get(list_cases).post(create_case),
        )
        .route(
            "/cases/{id}",
            get(get_case).put(update_case).delete(delete_case),
        )
        .route(
            "/cases/{id}/versions",
            get(list_case_versions).post(create_case_version),
        )
        .route(
            "/cases/{id}/steps",
            get(list_case_steps).put(replace_case_steps),
        )
        // Shared steps
        .route(
            "/projects/{project_id}/shared-steps",
            get(list_shared_steps).post(create_shared_step),
        )
        .route(
            "/shared-steps/{id}",
            get(get_shared_step)
                .put(update_shared_step)
                .delete(delete_shared_step),
        )
        // Runs / tests / results
        .route(
            "/projects/{project_id}/runs",
            get(list_runs).post(create_run),
        )
        .route("/runs/{id}", get(get_run).put(update_run))
        .route("/runs/{id}/events", get(run_events_sse))
        .route("/runs/{id}/tests", get(list_tests))
        .route("/runs/{id}/clusters", get(list_run_clusters))
        .route("/clusters/{id}", get(get_cluster))
        .route("/tests/{id}/results", post(create_result))
        .route("/runs/{id}/results/bulk", post(bulk_ingest_results))
        .merge(result_evidence_router())
        // Plans
        .route(
            "/projects/{project_id}/plans",
            get(list_plans).post(create_plan),
        )
        .route("/plans/{id}", get(get_plan).put(update_plan))
        // Configurations
        .route(
            "/projects/{project_id}/configuration-groups",
            get(list_config_groups).post(create_config_group),
        )
        .route(
            "/configuration-groups/{group_id}/configurations",
            get(list_configurations).post(create_configuration),
        )
        // Milestones
        .route(
            "/projects/{project_id}/milestones",
            get(list_milestones).post(create_milestone),
        )
        .route("/milestones/{id}", get(get_milestone).put(update_milestone))
        // Requirements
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
            post(link_requirement_cases).delete(unlink_requirement_case),
        )
        // Attachments
        .route("/attachments", post(upload_attachment))
        .route(
            "/attachments/{id}",
            get(download_attachment).delete(delete_attachment),
        )
        // Reports
        .route(
            "/projects/{project_id}/reports/summary",
            get(report_summary),
        )
        .route("/runs/{id}/reports/summary", get(run_report_summary))
        // Search
        .route("/search", get(search))
        // Webhooks
        .route(
            "/projects/{project_id}/webhooks",
            get(list_webhooks).post(create_webhook),
        )
        .route("/webhooks/{id}", put(update_webhook).delete(delete_webhook))
        .route("/webhooks/{id}/ping", post(ping_webhook_handler))
        // Admin
        .route("/admin/users", get(list_users))
        // Imports
        .route("/imports/testlink-xml", post(import_testlink_xml))
        .route("/imports/testrail-csv", post(import_testrail_csv))
        // Integrations / docs
        .route("/integrations/oidc", get(oidc_status))
        .route("/docs/saml", get(saml_docs))
        // AI stub
        .route("/ai/draft-case", post(ai_draft_case))
        // MCP-like
        .route("/mcp/tools", get(mcp_tools))
        .route("/mcp/call", post(mcp_call))
}

/// Result reads and artifact uploads. The body limit is raised here so a trace
/// can exceed the 2 MiB default without raising it for every JSON route.
fn result_evidence_router() -> Router<AppState> {
    Router::new()
        .route("/results/{id}", get(get_result))
        .route(
            "/results/{id}/artifacts",
            post(upload_result_artifact).get(list_result_artifacts),
        )
        .route(
            "/results/{id}/artifacts/{artifact_id}",
            get(download_result_artifact).delete(delete_result_artifact),
        )
        .layer(DefaultBodyLimit::max(MAX_ARTIFACT_BODY))
}

/// Largest accepted result-artifact file. Multipart overhead sits on top.
const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ARTIFACT_BODY: usize = MAX_ARTIFACT_BYTES + 256 * 1024;

// ---------------------------------------------------------------------------
// Health / Auth
// ---------------------------------------------------------------------------

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "suitrun" }))
}

async fn auth_login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> AppResult<Json<Value>> {
    let resp = login(&state, body).await?;
    Ok(Json(json!(resp)))
}

async fn auth_me(user: AuthUser) -> Json<Value> {
    Json(json!(user))
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateProject {
    key: String,
    name: String,
    #[serde(default)]
    description: String,
}

async fn list_projects(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, String, String, i64, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, key, name, description, case_counter, created_at FROM projects ORDER BY name"#,
    )
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, key, name, description, case_counter, created_at)| {
            json!({
                "id": id, "key": key, "name": name, "description": description,
                "case_counter": case_counter, "created_at": created_at
            })
        })
        .collect::<Vec<_>>())))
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

// ---------------------------------------------------------------------------
// Folders
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateCase {
    folder_id: Uuid,
    title: String,
    #[serde(default = "default_priority")]
    priority: String,
    #[serde(default = "default_case_type")]
    case_type: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    preconditions: String,
    #[serde(default)]
    steps: Vec<CaseStepInput>,
}

fn default_priority() -> String {
    "medium".into()
}
fn default_case_type() -> String {
    "functional".into()
}

#[derive(Debug, Deserialize, Serialize, Clone, utoipa::ToSchema)]
pub struct CaseStepInput {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub expected: String,
    pub shared_step_id: Option<Uuid>,
}

async fn list_cases(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListCasesQuery>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let limit = clamp_limit(q.limit.unwrap_or(50));
    let offset = q.offset.unwrap_or(0).max(0);
    let rows: Vec<(
        Uuid,
        Uuid,
        String,
        String,
        String,
        String,
        i32,
        chrono::DateTime<Utc>,
    )> = if let Some(folder_id) = q.folder_id {
        sqlx::query_as(
                r#"
                SELECT id, folder_id, external_key, title, priority, case_type, current_version, updated_at
                FROM cases WHERE project_id = $1 AND folder_id = $2
                ORDER BY external_key
                LIMIT $3 OFFSET $4
                "#,
            )
            .bind(project_id)
            .bind(folder_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.db)
            .await?
    } else {
        sqlx::query_as(
                r#"
                SELECT id, folder_id, external_key, title, priority, case_type, current_version, updated_at
                FROM cases WHERE project_id = $1
                ORDER BY external_key
                LIMIT $2 OFFSET $3
                "#,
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

    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, folder_id, external_key, title, priority, case_type, current_version, updated_at)| {
            json!({
                "id": id, "folder_id": folder_id, "external_key": external_key, "title": title,
                "priority": priority, "case_type": case_type, "current_version": current_version,
                "updated_at": updated_at, "project_id": project_id
            })
        })
        .collect();

    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset
    })))
}

#[derive(Debug, Deserialize)]
struct ListCasesQuery {
    folder_id: Option<Uuid>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn create_case(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateCase>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;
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
        r#"
        INSERT INTO cases (project_id, folder_id, external_key, title, priority, case_type, tags, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.folder_id)
    .bind(&external_key)
    .bind(&body.title)
    .bind(&body.priority)
    .bind(&body.case_type)
    .bind(&body.tags)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let version_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO case_versions (case_id, version, summary, preconditions, created_by)
        VALUES ($1, 1, $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(case_id)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"
            INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id)
            VALUES ($1, $2, $3, $4, $5)
            "#,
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

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": case_id,
            "external_key": external_key,
            "title": body.title,
            "project_id": project_id,
            "current_version": 1
        })),
    ))
}

async fn get_case(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, Uuid, String, String, String, String, Vec<String>, i32)> =
        sqlx::query_as(
            r#"
            SELECT id, project_id, folder_id, external_key, title, priority, case_type, tags, current_version
            FROM cases WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let Some((
        id,
        project_id,
        folder_id,
        external_key,
        title,
        priority,
        case_type,
        tags,
        current_version,
    )) = row
    else {
        return Err(AppError::NotFound);
    };

    let version: Option<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id, summary, preconditions FROM case_versions WHERE case_id = $1 AND version = $2"#,
    )
    .bind(id)
    .bind(current_version)
    .fetch_optional(&state.db)
    .await?;

    let mut steps = Vec::new();
    if let Some((version_id, _, _)) = &version {
        let step_rows: Vec<(i32, String, String, Option<Uuid>)> = sqlx::query_as(
            r#"SELECT position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position"#,
        )
        .bind(version_id)
        .fetch_all(&state.db)
        .await?;
        steps = step_rows
            .into_iter()
            .map(|(position, action, expected, shared_step_id)| {
                json!({ "position": position, "action": action, "expected": expected, "shared_step_id": shared_step_id })
            })
            .collect();
    }

    let (summary, preconditions) = version.map(|(_, s, p)| (s, p)).unwrap_or_default();

    Ok(Json(json!({
        "id": id,
        "project_id": project_id,
        "folder_id": folder_id,
        "external_key": external_key,
        "title": title,
        "priority": priority,
        "case_type": case_type,
        "tags": tags,
        "current_version": current_version,
        "summary": summary,
        "preconditions": preconditions,
        "steps": steps
    })))
}

#[derive(Debug, Deserialize)]
struct UpdateCase {
    title: Option<String>,
    folder_id: Option<Uuid>,
    priority: Option<String>,
    case_type: Option<String>,
    tags: Option<Vec<String>>,
}

async fn update_case(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCase>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let n = sqlx::query(
        r#"
        UPDATE cases SET
          title = COALESCE($2, title),
          folder_id = COALESCE($3, folder_id),
          priority = COALESCE($4, priority),
          case_type = COALESCE($5, case_type),
          tags = COALESCE($6, tags),
          updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.title.as_deref())
    .bind(body.folder_id)
    .bind(body.priority.as_deref())
    .bind(body.case_type.as_deref())
    .bind(body.tags.as_ref())
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_case(State(state), user, Path(id)).await
}

async fn delete_case(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let n = sqlx::query("DELETE FROM cases WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn list_case_versions(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, i32, String, String, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, version, summary, preconditions, created_at FROM case_versions WHERE case_id = $1 ORDER BY version DESC"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(vid, version, summary, preconditions, created_at)| {
            json!({ "id": vid, "version": version, "summary": summary, "preconditions": preconditions, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

#[derive(Debug, Deserialize)]
struct CreateCaseVersion {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    preconditions: String,
    #[serde(default)]
    steps: Vec<CaseStepInput>,
}

async fn create_case_version(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateCaseVersion>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;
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

    let version_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO case_versions (case_id, version, summary, preconditions, created_by)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(id)
    .bind(next)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id) VALUES ($1,$2,$3,$4,$5)"#,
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
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": version_id, "version": next, "case_id": id })),
    ))
}

async fn list_case_steps(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let version_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT cv.id FROM case_versions cv
        JOIN cases c ON c.id = cv.case_id AND c.current_version = cv.version
        WHERE c.id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(version_id) = version_id else {
        return Err(AppError::NotFound);
    };
    let rows: Vec<(Uuid, i32, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position"#,
    )
    .bind(version_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(sid, position, action, expected, shared_step_id)| {
            json!({ "id": sid, "position": position, "action": action, "expected": expected, "shared_step_id": shared_step_id })
        })
        .collect::<Vec<_>>())))
}

async fn replace_case_steps(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<Vec<CaseStepInput>>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    // Create a new version with replaced steps
    create_case_version(
        State(state),
        user,
        Path(id),
        Json(CreateCaseVersion {
            summary: String::new(),
            preconditions: String::new(),
            steps: body,
        }),
    )
    .await
    .map(|(_, j)| j)
}

// ---------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateSharedStep {
    name: String,
    #[serde(default)]
    content: Value,
}

async fn list_shared_steps(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, Value, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, content, updated_at FROM shared_steps WHERE project_id = $1 ORDER BY name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, content, updated_at)| {
            json!({ "id": id, "name": name, "content": content, "updated_at": updated_at, "project_id": project_id })
        })
        .collect::<Vec<_>>())))
}

async fn create_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;
    let content = if body.content.is_null() {
        json!([])
    } else {
        body.content
    };
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO shared_steps (project_id, name, content) VALUES ($1, $2, $3) RETURNING id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .bind(&content)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn get_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, Value)> =
        sqlx::query_as(r#"SELECT id, project_id, name, content FROM shared_steps WHERE id = $1"#)
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some((id, project_id, name, content)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "project_id": project_id, "name": name, "content": content }),
    ))
}

async fn update_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let n = sqlx::query(
        r#"UPDATE shared_steps SET name = $2, content = $3, updated_at = now() WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.content)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_shared_step(State(state), user, Path(id)).await
}

async fn delete_shared_step(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let n = sqlx::query("DELETE FROM shared_steps WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Runs / tests / results
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateRun {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    build_label: String,
    plan_id: Option<Uuid>,
    milestone_id: Option<Uuid>,
    #[serde(default)]
    case_ids: Vec<Uuid>,
    #[serde(default)]
    folder_id: Option<Uuid>,
    #[serde(default)]
    include_all: bool,
}

async fn list_runs(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let limit = clamp_limit(q.limit);
    let offset = q.offset.max(0);
    let rows: Vec<(
        Uuid,
        String,
        String,
        String,
        Option<Uuid>,
        chrono::DateTime<Utc>,
    )> = sqlx::query_as(
        r#"
            SELECT id, name, status, build_label, plan_id, created_at
            FROM runs WHERE project_id = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
    )
    .bind(project_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM runs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, status, build_label, plan_id, created_at)| {
            json!({
                "id": id, "name": name, "status": status, "build_label": build_label,
                "plan_id": plan_id, "created_at": created_at, "project_id": project_id
            })
        })
        .collect();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset
    })))
}

async fn create_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRun>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("runs.manage")?;
    let mut tx = state.db.begin().await?;

    let run_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO runs (project_id, plan_id, milestone_id, name, description, build_label, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.plan_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(&body.build_label)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let case_rows: Vec<(Uuid, Uuid)> = if !body.case_ids.is_empty() {
        let mut out = Vec::new();
        for case_id in &body.case_ids {
            let row: Option<(Uuid, i32)> = sqlx::query_as(
                "SELECT id, current_version FROM cases WHERE id = $1 AND project_id = $2",
            )
            .bind(case_id)
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((cid, ver)) = row {
                let version_id: Uuid = sqlx::query_scalar(
                    "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
                )
                .bind(cid)
                .bind(ver)
                .fetch_one(&mut *tx)
                .await?;
                out.push((cid, version_id));
            }
        }
        out
    } else {
        let cases: Vec<(Uuid, i32)> = if let Some(folder_id) = body.folder_id {
            sqlx::query_as(
                "SELECT id, current_version FROM cases WHERE project_id = $1 AND folder_id = $2",
            )
            .bind(project_id)
            .bind(folder_id)
            .fetch_all(&mut *tx)
            .await?
        } else if body.include_all {
            sqlx::query_as("SELECT id, current_version FROM cases WHERE project_id = $1")
                .bind(project_id)
                .fetch_all(&mut *tx)
                .await?
        } else {
            Vec::new()
        };
        let mut out = Vec::new();
        for (cid, ver) in cases {
            let version_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
            )
            .bind(cid)
            .bind(ver)
            .fetch_one(&mut *tx)
            .await?;
            out.push((cid, version_id));
        }
        out
    };

    for (pos, (case_id, case_version_id)) in case_rows.iter().enumerate() {
        sqlx::query(
            r#"
            INSERT INTO tests (run_id, case_id, case_version_id, position)
            VALUES ($1, $2, $3, $4)
            "#,
        )
        .bind(run_id)
        .bind(case_id)
        .bind(case_version_id)
        .bind(pos as i32)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "run.created".into(),
        payload: json!({ "name": body.name, "test_count": case_rows.len() }),
    });

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": run_id,
            "name": body.name,
            "project_id": project_id,
            "test_count": case_rows.len()
        })),
    ))
}

async fn get_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(
        Uuid,
        Uuid,
        String,
        String,
        String,
        String,
        Option<Uuid>,
        chrono::DateTime<Utc>,
    )> = sqlx::query_as(
        r#"
            SELECT id, project_id, name, description, build_label, status, plan_id, created_at
            FROM runs WHERE id = $1
            "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, build_label, status, plan_id, created_at)) = row
    else {
        return Err(AppError::NotFound);
    };
    let test_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tests WHERE run_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({
        "id": id, "project_id": project_id, "name": name, "description": description,
        "build_label": build_label, "status": status, "plan_id": plan_id,
        "created_at": created_at, "test_count": test_count
    })))
}

#[derive(Debug, Deserialize)]
struct UpdateRun {
    name: Option<String>,
    description: Option<String>,
    status: Option<String>,
    build_label: Option<String>,
}

async fn update_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateRun>,
) -> AppResult<Json<Value>> {
    user.require("runs.manage")?;
    let status = body.status.as_deref();
    let mut tx = state.db.begin().await?;
    let project_id: Option<Uuid> =
        sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(project_id) = project_id else {
        return Err(AppError::NotFound);
    };
    let n = sqlx::query(
        r#"
        UPDATE runs SET
          name = COALESCE($2, name),
          description = COALESCE($3, description),
          status = COALESCE($4, status),
          build_label = COALESCE($5, build_label),
          closed_at = CASE WHEN $4 = 'closed' THEN now() ELSE closed_at END
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.description.as_deref())
    .bind(status)
    .bind(body.build_label.as_deref())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    // `run.updated` also fires on every result ingest, which is not "run complete".
    // The close request is the trigger. A second close while the job is still
    // pending or running inserts nothing.
    let enqueued = if status == Some("closed") {
        jobs::enqueue_triage(&mut *tx, id).await?
    } else {
        None
    };
    tx.commit().await?;

    if status == Some("closed") {
        match enqueued {
            Some(job_id) => tracing::info!(run_id = %id, %job_id, "enqueued triage job"),
            None => tracing::info!(run_id = %id, "triage job already pending or running"),
        }
        let payload = json!({ "run_id": id, "status": "closed" });
        let _ = state.run_events.send(RunEvent {
            run_id: id,
            kind: "run.updated".into(),
            payload: payload.clone(),
        });
        spawn_deliver_event(state.clone(), project_id, "run.updated", payload);
    }
    get_run(State(state), user, Path(id)).await
}

async fn run_events_sse(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    user.require("cases.view")?;
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM runs WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }

    let rx = state.run_events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |msg| {
        let run_id = id;
        async move {
            match msg {
                Ok(ev) if ev.run_id == run_id => {
                    let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                    Some(Ok(Event::default().event(&ev.kind).data(data)))
                }
                _ => None,
            }
        }
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn list_tests(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, Uuid, String, String, Option<Uuid>, i32)> = sqlx::query_as(
        r#"
        SELECT t.id, t.case_id, c.external_key, t.latest_status, t.assignee_id, t.position
        FROM tests t
        JOIN cases c ON c.id = t.case_id
        WHERE t.run_id = $1
        ORDER BY t.position
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(
            |(tid, case_id, external_key, latest_status, assignee_id, position)| {
                json!({
                    "id": tid, "case_id": case_id, "external_key": external_key,
                    "latest_status": latest_status, "assignee_id": assignee_id,
                    "position": position, "run_id": id
                })
            }
        )
        .collect::<Vec<_>>())))
}

/// Failure payload as reported by the runner, separate from the human `comment`.
#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct RawFailure {
    /// Exception or assertion type, for example `AssertionError`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub failure_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
}

/// Stored result, including evidence columns added for triage.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ResultRecord {
    pub id: Uuid,
    pub test_id: Uuid,
    pub status: String,
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    pub reporter_id: Option<Uuid>,
    pub created_at: chrono::DateTime<Utc>,
    /// Normalized fingerprint. Null until clustering fills it, unless the client sent one.
    pub error_signature: Option<String>,
    /// Environment name.
    pub env: Option<String>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution; `0` is accepted.
    pub attempt: Option<i32>,
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ResultArtifactRecord {
    pub id: Uuid,
    pub result_id: Uuid,
    pub project_id: Uuid,
    pub kind: String,
    pub filename: String,
    pub content_type: String,
    pub byte_size: i64,
    pub sha256: String,
    pub uploaded_by: Option<Uuid>,
    pub created_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateResult {
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(default)]
    pub error_signature: Option<String>,
    /// Environment name. A formal environments table is deferred.
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(default)]
    pub attempt: Option<i32>,
    #[serde(default)]
    pub raw_failure: Option<RawFailure>,
}

struct EvidenceWrite {
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<serde_json::Value>,
}

fn blank_to_none(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn evidence_write(
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<&RawFailure>,
    status: &str,
) -> AppResult<EvidenceWrite> {
    if let Some(attempt) = attempt {
        if attempt < 0 {
            return Err(AppError::BadRequest(
                "attempt must be zero or a positive integer".into(),
            ));
        }
    }
    let redacted = raw_failure.map(crate::triage::redact_raw_failure);
    let mut signature = blank_to_none(error_signature);
    if signature.is_none() && status == "failed" {
        if let Some(raw) = redacted.as_ref() {
            signature = crate::triage::signature_from_raw(raw);
        }
    }
    let raw_failure = redacted
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| AppError::BadRequest(format!("raw_failure: {e}")))?;
    Ok(EvidenceWrite {
        error_signature: signature,
        env: blank_to_none(env),
        commit_sha: blank_to_none(commit_sha),
        branch: blank_to_none(branch),
        attempt,
        raw_failure,
    })
}

async fn create_result(
    State(state): State<AppState>,
    user: AuthUser,
    Path(test_id): Path<Uuid>,
    Json(body): Json<CreateResult>,
) -> AppResult<(StatusCode, Json<ResultRecord>)> {
    user.require("results.edit")?;
    let evidence = evidence_write(
        body.error_signature.clone(),
        body.env.clone(),
        body.commit_sha.clone(),
        body.branch.clone(),
        body.attempt,
        body.raw_failure.as_ref(),
        &body.status,
    )?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT t.run_id, r.project_id FROM tests t JOIN runs r ON r.id = t.run_id WHERE t.id = $1",
    )
    .bind(test_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((run_id, project_id)) = row else {
        return Err(AppError::NotFound);
    };

    let result_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO results (
            test_id, status, comment, elapsed_ms, reporter_id,
            error_signature, env, commit_sha, branch, attempt, raw_failure
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id
        "#,
    )
    .bind(test_id)
    .bind(&body.status)
    .bind(&body.comment)
    .bind(body.elapsed_ms)
    .bind(user.id)
    .bind(&evidence.error_signature)
    .bind(&evidence.env)
    .bind(&evidence.commit_sha)
    .bind(&evidence.branch)
    .bind(evidence.attempt)
    .bind(&evidence.raw_failure)
    .fetch_one(&state.db)
    .await?;

    sqlx::query("UPDATE tests SET latest_status = $2 WHERE id = $1")
        .bind(test_id)
        .bind(&body.status)
        .execute(&state.db)
        .await?;

    let payload = json!({
        "test_id": test_id,
        "result_id": result_id,
        "status": body.status,
        "run_id": run_id
    });
    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "result.created".into(),
        payload: payload.clone(),
    });
    spawn_deliver_event(state.clone(), project_id, "result.created", payload);
    spawn_deliver_event(
        state.clone(),
        project_id,
        "run.updated",
        json!({ "run_id": run_id }),
    );

    let record = load_result(&state, result_id).await?;
    Ok((StatusCode::CREATED, Json(record)))
}

#[derive(Debug, sqlx::FromRow)]
struct ResultRow {
    id: Uuid,
    test_id: Uuid,
    status: String,
    comment: String,
    elapsed_ms: Option<i32>,
    reporter_id: Option<Uuid>,
    created_at: chrono::DateTime<Utc>,
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<serde_json::Value>,
}

impl ResultRow {
    fn into_record(self) -> AppResult<ResultRecord> {
        let raw_failure = match self.raw_failure {
            Some(value) if !value.is_null() => Some(
                serde_json::from_value(value)
                    .map_err(|e| AppError::Anyhow(anyhow::anyhow!("stored raw_failure: {e}")))?,
            ),
            _ => None,
        };
        Ok(ResultRecord {
            id: self.id,
            test_id: self.test_id,
            status: self.status,
            comment: self.comment,
            elapsed_ms: self.elapsed_ms,
            reporter_id: self.reporter_id,
            created_at: self.created_at,
            error_signature: self.error_signature,
            env: self.env,
            commit_sha: self.commit_sha,
            branch: self.branch,
            attempt: self.attempt,
            raw_failure,
        })
    }
}

async fn load_result(state: &AppState, id: Uuid) -> AppResult<ResultRecord> {
    let row: Option<ResultRow> = sqlx::query_as(
        r#"
        SELECT id, test_id, status, comment, elapsed_ms, reporter_id, created_at,
               error_signature, env, commit_sha, branch, attempt, raw_failure
        FROM results
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    row.ok_or(AppError::NotFound)?.into_record()
}

async fn get_result(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ResultRecord>> {
    user.require("cases.view")?;
    Ok(Json(load_result(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, Clone, utoipa::ToSchema)]
pub struct BulkResultItem {
    pub test_id: Option<Uuid>,
    pub case_external_key: Option<String>,
    pub case_title: Option<String>,
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(default)]
    pub error_signature: Option<String>,
    /// Environment name.
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(default)]
    pub attempt: Option<i32>,
    #[serde(default)]
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct BulkResults {
    #[serde(default)]
    pub dry_run: bool,
    /// Fixed strategy: external_key_then_title
    #[serde(default = "default_match_strategy")]
    pub r#match: String,
    pub results: Vec<BulkResultItem>,
}

fn default_match_strategy() -> String {
    "external_key_then_title".into()
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default = "default_limit")]
    limit: i64,
    #[serde(default)]
    offset: i64,
}

fn default_limit() -> i64 {
    50
}

fn clamp_limit(limit: i64) -> i64 {
    limit.clamp(1, 200)
}

async fn resolve_test_id(
    state: &AppState,
    run_id: Uuid,
    item: &BulkResultItem,
) -> AppResult<Option<(Uuid, String)>> {
    if let Some(tid) = item.test_id {
        let key: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.id = $1 AND t.run_id = $2
            "#,
        )
        .bind(tid)
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?;
        return Ok(key.map(|k| (tid, k)));
    }

    if let Some(ref key) = item.case_external_key {
        let found: Option<(Uuid, String)> = sqlx::query_as(
            r#"
            SELECT t.id, c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND c.external_key = $2
            "#,
        )
        .bind(run_id)
        .bind(key)
        .fetch_optional(&state.db)
        .await?;
        if found.is_some() {
            return Ok(found);
        }
    }

    if let Some(ref title) = item.case_title {
        let found: Option<(Uuid, String)> = sqlx::query_as(
            r#"
            SELECT t.id, c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND lower(c.title) = lower($2)
            "#,
        )
        .bind(run_id)
        .bind(title)
        .fetch_optional(&state.db)
        .await?;
        return Ok(found);
    }

    Ok(None)
}

async fn bulk_ingest_results(
    State(state): State<AppState>,
    user: AuthUser,
    Path(run_id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<BulkResults>,
) -> AppResult<Json<Value>> {
    user.require("results.edit")?;

    let body_hash = {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(&body).unwrap_or_default());
        hex::encode(hasher.finalize())
    };
    let route = format!("POST /runs/{run_id}/results/bulk");
    let idem_key = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if let Some(ref key) = idem_key {
        let existing: Option<(String, Value, chrono::DateTime<Utc>)> = sqlx::query_as(
            r#"
            SELECT body_hash, response, created_at FROM idempotency_keys
            WHERE key = $1 AND user_id = $2 AND route = $3
            "#,
        )
        .bind(key)
        .bind(user.id)
        .bind(&route)
        .fetch_optional(&state.db)
        .await?;
        if let Some((stored_hash, response, created_at)) = existing {
            if created_at + ChronoDuration::hours(24) < Utc::now() {
                sqlx::query(
                    "DELETE FROM idempotency_keys WHERE key = $1 AND user_id = $2 AND route = $3",
                )
                .bind(key)
                .bind(user.id)
                .bind(&route)
                .execute(&state.db)
                .await?;
            } else if stored_hash != body_hash {
                return Err(AppError::Conflict(
                    "Idempotency-Key reused with different body".into(),
                ));
            } else {
                return Ok(Json(response));
            }
        }
    }

    let mut created = 0usize;
    let mut matched = 0usize;
    let mut unmatched = Vec::new();
    let mut errors = Vec::new();
    let mut created_results = Vec::new();

    for (idx, item) in body.results.iter().enumerate() {
        match resolve_test_id(&state, run_id, item).await {
            Ok(Some((test_id, key))) => {
                matched += 1;
                if body.dry_run {
                    continue;
                }
                match create_result(
                    State(state.clone()),
                    user.clone(),
                    Path(test_id),
                    Json(CreateResult {
                        status: item.status.clone(),
                        comment: item.comment.clone(),
                        elapsed_ms: item.elapsed_ms,
                        error_signature: item.error_signature.clone(),
                        env: item.env.clone(),
                        commit_sha: item.commit_sha.clone(),
                        branch: item.branch.clone(),
                        attempt: item.attempt,
                        raw_failure: item.raw_failure.clone(),
                    }),
                )
                .await
                {
                    Ok((_, Json(record))) => {
                        created += 1;
                        created_results.push(json!({
                            "index": i32::try_from(idx).unwrap_or(i32::MAX),
                            "result_id": record.id,
                            "key": key,
                        }));
                    }
                    Err(e) => errors.push(json!({
                        "index": idx,
                        "key": key,
                        "error": e.to_string()
                    })),
                }
            }
            Ok(None) => {
                unmatched.push(json!({
                    "index": idx,
                    "key": item.case_external_key.clone().or(item.case_title.clone()),
                    "reason": "test not found in run"
                }));
            }
            Err(e) => errors.push(json!({ "index": idx, "error": e.to_string() })),
        }
    }

    let response = json!({
        "created": created,
        "matched": matched,
        "unmatched": unmatched,
        "errors": errors,
        "dry_run": body.dry_run,
        "match": body.r#match,
        "created_results": created_results,
    });

    if let Some(ref key) = idem_key {
        if !body.dry_run {
            let _ = sqlx::query(
                r#"
                INSERT INTO idempotency_keys (key, user_id, route, body_hash, response)
                VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT (key, user_id, route) DO UPDATE
                SET body_hash = EXCLUDED.body_hash,
                    response = EXCLUDED.response,
                    created_at = now()
                "#,
            )
            .bind(key)
            .bind(user.id)
            .bind(&route)
            .bind(&body_hash)
            .bind(&response)
            .execute(&state.db)
            .await;
        }
    }

    Ok(Json(response))
}

fn parse_artifact_kind(raw: &str) -> AppResult<&'static str> {
    let kind = raw.trim().to_ascii_lowercase();
    match kind.as_str() {
        "screenshot" => Ok("screenshot"),
        "trace" => Ok("trace"),
        "video" => Ok("video"),
        "log" => Ok("log"),
        "other" => Ok("other"),
        "" => Err(AppError::BadRequest(
            "kind is required (screenshot, trace, video, log, or other)".into(),
        )),
        _ => Err(AppError::BadRequest(
            "kind must be one of: screenshot, trace, video, log, other".into(),
        )),
    }
}

/// Client-supplied names are metadata only. Strip path components and unsafe chars.
fn safe_filename(raw: &str) -> String {
    let base = std::path::Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("upload.bin");
    let mut out = String::new();
    for c in base.chars() {
        if out.len() >= 180 {
            break;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push('_');
        }
    }
    let out = out.trim_matches('.').to_string();
    if out.is_empty() {
        "upload.bin".into()
    } else {
        out
    }
}

/// Quoted-string Content-Disposition value; blocks quote/CRLF header injection.
fn content_disposition_attachment(filename: &str) -> String {
    let safe: String = filename
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c if c.is_ascii() && !c.is_control() => c,
            _ => '_',
        })
        .take(180)
        .collect();
    let safe = if safe.is_empty() {
        "download"
    } else {
        safe.as_str()
    };
    format!("attachment; filename=\"{safe}\"")
}

struct StoredBytes {
    storage_key: String,
    sha256: String,
    byte_size: i64,
}

/// Persist bytes under a server-generated relative key. Never put client names in `storage_key`.
async fn store_bytes(
    root: &std::path::Path,
    storage_key: String,
    data: &[u8],
) -> AppResult<StoredBytes> {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let sha256 = hex::encode(hasher.finalize());
    let path = root.join(&storage_key);
    if !path.starts_with(root) {
        return Err(AppError::BadRequest("invalid storage key".into()));
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Anyhow(e.into()))?;
    }
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    file.write_all(data)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    Ok(StoredBytes {
        storage_key,
        sha256,
        byte_size: data.len() as i64,
    })
}

async fn result_project_id(state: &AppState, result_id: Uuid) -> AppResult<Uuid> {
    let project_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT r.project_id
        FROM results res
        JOIN tests t ON t.id = res.test_id
        JOIN runs r ON r.id = t.run_id
        WHERE res.id = $1
        "#,
    )
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    project_id.ok_or(AppError::NotFound)
}

#[derive(Debug, sqlx::FromRow)]
struct ArtifactRow {
    id: Uuid,
    result_id: Uuid,
    project_id: Uuid,
    kind: String,
    filename: String,
    content_type: String,
    byte_size: i64,
    sha256: String,
    uploaded_by: Option<Uuid>,
    created_at: chrono::DateTime<Utc>,
}

impl ArtifactRow {
    fn into_record(self) -> ResultArtifactRecord {
        ResultArtifactRecord {
            id: self.id,
            result_id: self.result_id,
            project_id: self.project_id,
            kind: self.kind,
            filename: self.filename,
            content_type: self.content_type,
            byte_size: self.byte_size,
            sha256: self.sha256,
            uploaded_by: self.uploaded_by,
            created_at: self.created_at,
        }
    }
}

async fn upload_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path(result_id): Path<Uuid>,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<ResultArtifactRecord>)> {
    user.require("results.edit")?;
    let project_id = result_project_id(&state, result_id).await?;

    let mut kind_raw: Option<String> = None;
    let mut filename = String::from("upload.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "kind" => {
                kind_raw = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| AppError::BadRequest(e.to_string()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = safe_filename(fname);
                }
                if let Some(ct) = field.content_type() {
                    content_type = ct.to_string();
                }
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?
                    .to_vec();
            }
            _ => {}
        }
    }

    let kind = parse_artifact_kind(kind_raw.as_deref().unwrap_or(""))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }
    if data.len() > MAX_ARTIFACT_BYTES {
        return Err(AppError::BadRequest(format!(
            "artifact exceeds {} MiB limit",
            MAX_ARTIFACT_BYTES / (1024 * 1024)
        )));
    }

    let stored = store_bytes(
        &state.config.attachment_dir,
        format!("{project_id}/results/{result_id}/{}", Uuid::new_v4()),
        &data,
    )
    .await?;

    let row: ArtifactRow = sqlx::query_as(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key, uploaded_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
        "#,
    )
    .bind(result_id)
    .bind(project_id)
    .bind(kind)
    .bind(&filename)
    .bind(&content_type)
    .bind(stored.byte_size)
    .bind(&stored.sha256)
    .bind(&stored.storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(row.into_record())))
}

async fn list_result_artifacts(
    State(state): State<AppState>,
    user: AuthUser,
    Path(result_id): Path<Uuid>,
) -> AppResult<Json<Vec<ResultArtifactRecord>>> {
    user.require("cases.view")?;
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM results WHERE id = $1")
        .bind(result_id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }
    let rows: Vec<ArtifactRow> = sqlx::query_as(
        r#"
        SELECT id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
        FROM result_artifacts
        WHERE result_id = $1
        ORDER BY created_at, id
        "#,
    )
    .bind(result_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter().map(ArtifactRow::into_record).collect(),
    ))
}

async fn download_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Response> {
    user.require("cases.view")?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"
        SELECT filename, content_type, storage_key
        FROM result_artifacts
        WHERE id = $1 AND result_id = $2
        "#,
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((filename, content_type, storage_key)) = row else {
        return Err(AppError::NotFound);
    };
    let path = state.config.attachment_dir.join(&storage_key);
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition_attachment(&filename),
        )
        .body(Body::from(data))
        .unwrap())
}

async fn delete_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    user.require("results.edit")?;
    let storage_key: Option<String> = sqlx::query_scalar(
        "SELECT storage_key FROM result_artifacts WHERE id = $1 AND result_id = $2",
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM result_artifacts WHERE id = $1 AND result_id = $2")
        .bind(artifact_id)
        .bind(result_id)
        .execute(&state.db)
        .await?;
    let path = state.config.attachment_dir.join(storage_key);
    let _ = tokio::fs::remove_file(path).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn ping_webhook_handler(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    Ok(Json(ping_webhook(&state, id).await?))
}

// ---------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreatePlan {
    name: String,
    #[serde(default)]
    description: String,
    milestone_id: Option<Uuid>,
}

async fn list_plans(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let rows: Vec<(Uuid, String, String, Option<Uuid>, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, description, milestone_id, created_at FROM plans WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, description, milestone_id, created_at)| {
            json!({ "id": id, "name": name, "description": description, "milestone_id": milestone_id, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

async fn create_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("runs.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO plans (project_id, milestone_id, name, description, created_by) VALUES ($1,$2,$3,$4,$5) RETURNING id"#,
    )
    .bind(project_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn get_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let row: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, project_id, name, description, milestone_id FROM plans WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, milestone_id)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(Json(
        json!({ "id": id, "project_id": project_id, "name": name, "description": description, "milestone_id": milestone_id }),
    ))
}

async fn update_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<Json<Value>> {
    user.require("runs.manage")?;
    let n = sqlx::query(
        r#"UPDATE plans SET name = $2, description = $3, milestone_id = $4 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.milestone_id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get_plan(State(state), user, Path(id)).await
}

// ---------------------------------------------------------------------------
// Configurations
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Milestones
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Requirements
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------

async fn upload_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;

    let mut owner_type = String::from("case");
    let mut owner_id: Option<Uuid> = None;
    let mut project_id: Option<Uuid> = None;
    let mut filename = String::from("upload.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "owner_type" => {
                owner_type = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
            }
            "owner_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                owner_id = Some(
                    Uuid::parse_str(&t).map_err(|_| AppError::BadRequest("bad owner_id".into()))?,
                );
            }
            "project_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                project_id = Some(
                    Uuid::parse_str(&t)
                        .map_err(|_| AppError::BadRequest("bad project_id".into()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = safe_filename(fname);
                }
                if let Some(ct) = field.content_type() {
                    content_type = ct.to_string();
                }
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?
                    .to_vec();
            }
            _ => {}
        }
    }

    let owner_id = owner_id.ok_or_else(|| AppError::BadRequest("owner_id required".into()))?;
    let project_id =
        project_id.ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }

    let stored = store_bytes(
        &state.config.attachment_dir,
        format!("{project_id}/{}", Uuid::new_v4()),
        &data,
    )
    .await?;

    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO attachments (owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key, uploaded_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
    )
    .bind(&owner_type)
    .bind(owner_id)
    .bind(project_id)
    .bind(&filename)
    .bind(&content_type)
    .bind(stored.byte_size)
    .bind(&stored.sha256)
    .bind(&stored.storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "filename": filename,
            "content_type": content_type,
            "byte_size": stored.byte_size,
            "sha256": stored.sha256
        })),
    ))
}

async fn download_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Response> {
    user.require("cases.view")?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"SELECT filename, content_type, storage_key FROM attachments WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((filename, content_type, storage_key)) = row else {
        return Err(AppError::NotFound);
    };
    let path: PathBuf = state.config.attachment_dir.join(&storage_key);
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition_attachment(&filename),
        )
        .body(Body::from(data))
        .unwrap())
}

async fn delete_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let storage_key: Option<String> =
        sqlx::query_scalar("SELECT storage_key FROM attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    let path = state.config.attachment_dir.join(storage_key);
    let _ = tokio::fs::remove_file(path).await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

async fn report_summary(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("reports.view")?;
    let case_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cases WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let run_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let status_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT t.latest_status, COUNT(*)
        FROM tests t
        JOIN runs r ON r.id = t.run_id
        WHERE r.project_id = $1
        GROUP BY t.latest_status
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    let by_status: Value = status_rows
        .into_iter()
        .map(|(s, c)| (s, json!(c)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    Ok(Json(json!({
        "project_id": project_id,
        "case_count": case_count,
        "run_count": run_count,
        "tests_by_status": by_status
    })))
}

async fn run_report_summary(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("reports.view")?;
    let status_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT latest_status, COUNT(*) FROM tests WHERE run_id = $1 GROUP BY latest_status"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = status_rows.iter().map(|(_, c)| c).sum();
    let by_status: Value = status_rows
        .into_iter()
        .map(|(s, c)| (s, json!(c)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    Ok(Json(
        json!({ "run_id": id, "total": total, "by_status": by_status }),
    ))
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    project_id: Option<Uuid>,
}

async fn search(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    let pattern = format!("%{}%", q.q);
    let rows: Vec<(Uuid, Uuid, String, String)> = if let Some(pid) = q.project_id {
        sqlx::query_as(
            r#"
            SELECT id, project_id, external_key, title FROM cases
            WHERE project_id = $1 AND (title ILIKE $2 OR external_key ILIKE $2)
            ORDER BY title LIMIT 50
            "#,
        )
        .bind(pid)
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_as(
            r#"
            SELECT id, project_id, external_key, title FROM cases
            WHERE title ILIKE $1 OR external_key ILIKE $1
            ORDER BY title LIMIT 50
            "#,
        )
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(json!({
        "query": q.q,
        "results": rows.into_iter().map(|(id, project_id, external_key, title)| {
            json!({ "type": "case", "id": id, "project_id": project_id, "external_key": external_key, "title": title })
        }).collect::<Vec<_>>()
    })))
}

// ---------------------------------------------------------------------------
// Webhooks
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateWebhook {
    url: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default = "default_true")]
    is_active: bool,
}

fn default_true() -> bool {
    true
}

async fn list_webhooks(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let rows: Vec<(Uuid, String, Vec<String>, bool, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, url, events, is_active, created_at)| {
            json!({ "id": id, "url": url, "events": events, "is_active": is_active, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

async fn create_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("integrations.manage")?;
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, is_active)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "url": body.url, "events": body.events })),
    ))
}

async fn update_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let n = sqlx::query(
        r#"UPDATE webhooks SET url = $2, secret = $3, events = $4, is_active = $5 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(json!({ "id": id, "updated": true })))
}

async fn delete_webhook(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("integrations.manage")?;
    let n = sqlx::query("DELETE FROM webhooks WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Admin
// ---------------------------------------------------------------------------

async fn list_users(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    user.require("users.manage")?;
    let rows: Vec<(Uuid, String, String, String, bool, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name, u.is_active, u.created_at
        FROM users u JOIN roles r ON r.id = u.global_role_id
        ORDER BY u.email
        "#,
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, email, display_name, role, is_active, created_at)| {
            json!({
                "id": id, "email": email, "display_name": display_name,
                "role": role, "is_active": is_active, "created_at": created_at
            })
        })
        .collect::<Vec<_>>())))
}

// ---------------------------------------------------------------------------
// Imports
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ImportBody {
    project_id: Uuid,
    folder_id: Option<Uuid>,
    content: String,
}

async fn ensure_import_folder(
    state: &AppState,
    project_id: Uuid,
    folder_id: Option<Uuid>,
) -> AppResult<Uuid> {
    if let Some(fid) = folder_id {
        return Ok(fid);
    }
    let root: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM folders WHERE project_id = $1 AND parent_id IS NULL ORDER BY position LIMIT 1"#,
    )
    .bind(project_id)
    .fetch_optional(&state.db)
    .await?;
    root.ok_or_else(|| AppError::BadRequest("no root folder; create a project first".into()))
}

async fn import_cases_into_project(
    state: &AppState,
    user: &AuthUser,
    project_id: Uuid,
    folder_id: Uuid,
    cases: Vec<crate::imports::ImportedCase>,
) -> AppResult<Json<Value>> {
    let mut created = 0usize;
    let mut imported = Vec::new();
    for c in cases {
        let create = CreateCase {
            folder_id,
            title: c.title.clone(),
            priority: "medium".into(),
            case_type: "functional".into(),
            tags: vec!["imported".into()],
            summary: c.summary.clone(),
            preconditions: c.preconditions.clone(),
            steps: c
                .steps
                .iter()
                .map(|(a, e)| CaseStepInput {
                    action: a.clone(),
                    expected: e.clone(),
                    shared_step_id: None,
                })
                .collect(),
        };
        match create_case(
            State(state.clone()),
            user.clone(),
            Path(project_id),
            Json(create),
        )
        .await
        {
            Ok((_, Json(v))) => {
                created += 1;
                imported.push(v);
            }
            Err(e) => {
                imported.push(json!({ "error": e.to_string(), "title": c.title }));
            }
        }
    }
    Ok(Json(json!({ "created": created, "cases": imported })))
}

async fn import_testlink_xml(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let cases = parse_testlink_xml(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

async fn import_testrail_csv(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    // Preview mode helpers used elsewhere
    let _preview: Vec<_> = cases.iter().map(imported_case_to_json).collect();
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

// ---------------------------------------------------------------------------
// Integrations / AI / MCP
// ---------------------------------------------------------------------------

async fn oidc_status(State(state): State<AppState>) -> Json<Value> {
    let enabled = state.config.oidc_issuer.is_some() && state.config.oidc_client_id.is_some();
    Json(json!({
        "enabled": enabled,
        "issuer": state.config.oidc_issuer,
        "client_id": state.config.oidc_client_id,
    }))
}

async fn saml_docs() -> Json<Value> {
    Json(json!({
        "status": "planned",
        "docs": "https://docs.suitrun.dev/integrations/saml",
        "message": "SAML SSO is documented; enable via enterprise config when available."
    }))
}

#[derive(Debug, Deserialize)]
struct AiDraftRequest {
    title: String,
    #[serde(default)]
    context: String,
}

async fn ai_draft_case(user: AuthUser, Json(body): Json<AiDraftRequest>) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let steps = vec![
        json!({ "action": format!("Prepare environment for: {}", body.title), "expected": "Environment is ready" }),
        json!({ "action": format!("Execute primary flow for: {}", body.title), "expected": "Flow completes without errors" }),
        json!({ "action": "Verify side effects and cleanup", "expected": "System state matches expectations" }),
    ];
    Ok(Json(json!({
        "title": body.title,
        "summary": format!("Draft generated for '{}'. {}", body.title, body.context),
        "preconditions": "User is authenticated with appropriate permissions.",
        "steps": steps,
        "source": "stub"
    })))
}

async fn mcp_tools() -> Json<Value> {
    Json(json!({
        "tools": [
            {
                "name": "list_projects",
                "description": "List Suitrun projects",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "list_cases",
                "description": "List cases in a project",
                "inputSchema": {
                    "type": "object",
                    "properties": { "project_id": { "type": "string", "format": "uuid" } },
                    "required": ["project_id"]
                }
            },
            {
                "name": "list_runs",
                "description": "List runs in a project",
                "inputSchema": {
                    "type": "object",
                    "properties": { "project_id": { "type": "string", "format": "uuid" } },
                    "required": ["project_id"]
                }
            }
        ]
    }))
}

#[derive(Debug, Deserialize)]
struct McpCall {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn mcp_call(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<McpCall>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    match body.name.as_str() {
        "list_projects" => list_projects(State(state), user).await,
        "list_cases" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            list_cases(
                State(state),
                user,
                Path(project_id),
                Query(ListCasesQuery {
                    folder_id: None,
                    limit: Some(50),
                    offset: Some(0),
                }),
            )
            .await
        }
        "list_runs" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            list_runs(
                State(state),
                user,
                Path(project_id),
                Query(ListQuery {
                    limit: 50,
                    offset: 0,
                }),
            )
            .await
        }
        other => Err(AppError::BadRequest(format!("unknown tool: {other}"))),
    }
}

// ---------------------------------------------------------------------------
// Triage clusters (issue #7)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterRecord {
    pub id: Uuid,
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub signature: String,
    pub size: i32,
    pub representative_result_id: Option<Uuid>,
    pub representative_text: String,
    /// Data-only flake summary. Never gates CI.
    pub flake_stats: serde_json::Value,
    pub created_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterMemberRecord {
    pub result_id: Uuid,
    pub test_id: Uuid,
    pub case_title: String,
    pub status: String,
    pub attempt: Option<i32>,
    pub error_signature: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ClusterDetail {
    pub cluster: ClusterRecord,
    pub members: Vec<ClusterMemberRecord>,
}

async fn list_run_clusters(
    State(state): State<AppState>,
    user: AuthUser,
    Path(run_id): Path<Uuid>,
) -> AppResult<Json<Vec<ClusterRecord>>> {
    user.require("cases.view")?;
    if sqlx::query_scalar::<_, Uuid>("SELECT id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let rows = sqlx::query_as::<_, ClusterRecord>(
        r#"
        SELECT id, run_id, project_id, signature, size, representative_result_id,
               representative_text, flake_stats, created_at
        FROM result_clusters WHERE run_id = $1
        ORDER BY size DESC, signature
        "#,
    )
    .bind(run_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn get_cluster(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ClusterDetail>> {
    user.require("cases.view")?;
    let Some(cluster) = sqlx::query_as::<_, ClusterRecord>(
        r#"
        SELECT id, run_id, project_id, signature, size, representative_result_id,
               representative_text, flake_stats, created_at
        FROM result_clusters WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    else {
        return Err(AppError::NotFound);
    };
    let members = sqlx::query_as::<_, ClusterMemberRecord>(
        r#"
        SELECT r.id AS result_id, r.test_id, c.title AS case_title,
               r.status, r.attempt, r.error_signature
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        JOIN cases c ON c.id = t.case_id
        WHERE m.cluster_id = $1
        ORDER BY r.created_at, r.id
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(ClusterDetail { cluster, members }))
}

#[cfg(test)]
mod storage_path_tests {
    use super::{content_disposition_attachment, safe_filename};

    #[test]
    fn safe_filename_strips_traversal_and_absolute_paths() {
        assert_eq!(safe_filename("../../escape.txt"), "escape.txt");
        assert_eq!(safe_filename("/etc/passwd"), "passwd");
        assert_eq!(safe_filename("a/b/c.bin"), "c.bin");
        // Backslash is not a path separator on Unix; it is stripped as unsafe.
        let win = safe_filename(r"..\..\windows\system32\x");
        assert!(!win.contains('\\'));
        assert!(!win.contains('/'));
    }

    #[test]
    fn safe_filename_flattens_encoded_separators() {
        // Multipart filenames are not URL-decoded; %2F is not a path separator.
        // Non-alnum chars (including '%') are stripped, so the name stays a single component.
        assert_eq!(safe_filename("..%2Fescape.txt"), "2Fescape.txt");
        assert_eq!(safe_filename("%2e%2e%2fescape.txt"), "2e2e2fescape.txt");
        for raw in ["..%2Fescape.txt", "%2e%2e%2fescape.txt", "a%5Cb.bin"] {
            let name = safe_filename(raw);
            assert!(!name.contains('/'), "{raw} -> {name}");
            assert!(!name.contains('\\'), "{raw} -> {name}");
        }
    }

    #[test]
    fn content_disposition_escapes_quotes_and_crlf() {
        let header = content_disposition_attachment("say\"hi\r\nX-Injected: 1.txt");
        assert!(!header.contains('\r'));
        assert!(!header.contains('\n'));
        assert_eq!(
            header,
            "attachment; filename=\"say_hi__X-Injected: 1.txt\""
        );
    }
}

#[cfg(test)]
mod cli_payload_tests {
    use super::BulkResultItem;

    #[test]
    fn junit_cli_shape_deserializes_without_test_id() {
        let raw = r#"{
            "case_external_key":"com.example.LoginTest.signs in",
            "case_title":"signs in",
            "status":"failed",
            "comment":"AssertionError: expected true",
            "elapsed_ms":1500,
            "env":"ci",
            "commit_sha":"abc",
            "branch":"main",
            "attempt":1,
            "raw_failure":{
                "type":"AssertionError",
                "message":"expected true",
                "stack":"at Foo.java:1",
                "stdout":"log",
                "stderr":"warn"
            }
        }"#;
        let item: BulkResultItem = serde_json::from_str(raw).expect("cli payload");
        assert!(item.test_id.is_none());
        assert_eq!(item.attempt, Some(1));
        assert_eq!(item.env.as_deref(), Some("ci"));
        let raw = item.raw_failure.expect("raw_failure");
        assert_eq!(raw.failure_type.as_deref(), Some("AssertionError"));
        assert_eq!(raw.stdout.as_deref(), Some("log"));
    }
}
