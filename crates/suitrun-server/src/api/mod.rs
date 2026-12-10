use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{
    create_api_token, list_api_tokens, login, revoke_api_token, AuthUser, LoginRequest,
    LoginResponse,
};
use crate::error::AppResult;
use crate::openapi::HealthResponse;
use crate::state::AppState;

pub(crate) mod admin;
pub(crate) mod cases;
pub(crate) mod plans;
mod prelude;
pub(crate) mod projects;
pub(crate) mod reports;
pub(crate) mod results;
pub(crate) mod runs;
pub(crate) mod storage;

pub use cases::{Case, CaseCreated, CaseStepInput, CaseVersionCreated, CreateCase};
pub use plans::{CreatePlan, Plan, PlanCreated};
pub use projects::{CreateProject, Project, ProjectCreated};
pub use reports::{SearchHit, SearchOut};
pub use results::{AttachmentCreated, CreateResult, ResultArtifactRecord, ResultRecord};
pub use runs::{
    ClusterDetail, ClusterMemberRecord, ClusterRecord, CreateRun, Run, RunCreated, TestInRun,
};
pub use suitrun_api_types::{BulkResultItem, BulkResults, RawFailure};

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct IdUpdated {
    pub id: Uuid,
    pub updated: bool,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams, utoipa::ToSchema, schemars::JsonSchema)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

pub(crate) fn default_limit() -> i64 {
    50
}

pub(crate) fn clamp_limit(limit: i64) -> i64 {
    limit.clamp(1, 200)
}

impl ListQuery {
    pub(crate) fn bounds(&self) -> (i64, i64) {
        (clamp_limit(self.limit), self.offset.max(0))
    }
}

/// Paginated list: `items_sql` binds `$1` scope, `$2` limit, `$3` offset.
pub(crate) async fn list_scoped_page<T>(
    db: &sqlx::PgPool,
    items_sql: &'static str,
    count_sql: &'static str,
    scope_id: Uuid,
    q: ListQuery,
) -> AppResult<Page<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    let (limit, offset) = q.bounds();
    let items = sqlx::query_as(items_sql)
        .bind(scope_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(db)
        .await?;
    let total: i64 = sqlx::query_scalar(count_sql)
        .bind(scope_id)
        .fetch_one(db)
        .await?;
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

/// Paginated list with no scope: `items_sql` binds `$1` limit, `$2` offset.
pub(crate) async fn list_page<T>(
    db: &sqlx::PgPool,
    items_sql: &'static str,
    count_sql: &'static str,
    q: ListQuery,
) -> AppResult<Page<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    let (limit, offset) = q.bounds();
    let items = sqlx::query_as(items_sql)
        .bind(limit)
        .bind(offset)
        .fetch_all(db)
        .await?;
    let total: i64 = sqlx::query_scalar(count_sql).fetch_one(db).await?;
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

pub(crate) async fn delete_id(
    db: &sqlx::PgPool,
    sql: &'static str,
    id: Uuid,
) -> AppResult<StatusCode> {
    let n = sqlx::query(sql).bind(id).execute(db).await?.rows_affected();
    if n == 0 {
        Err(crate::error::AppError::NotFound)
    } else {
        Ok(StatusCode::NO_CONTENT)
    }
}

pub(crate) async fn fetch_one<T>(db: &sqlx::PgPool, sql: &'static str, id: Uuid) -> AppResult<T>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(crate::error::AppError::NotFound)
}

pub(crate) fn ensure_affected(n: u64) -> AppResult<()> {
    if n == 0 {
        Err(crate::error::AppError::NotFound)
    } else {
        Ok(())
    }
}

/// Entity kinds whose owning `project_id` can be resolved for authz.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Owned {
    Case,
    CaseStep,
    Folder,
    Run,
    Plan,
    Milestone,
    Requirement,
    SharedStep,
    ConfigGroup,
    Webhook,
    Attachment,
    Artifact,
    Result,
    Cluster,
}

impl Owned {
    fn sql(self) -> &'static str {
        match self {
            Self::Case => "SELECT project_id FROM cases WHERE id = $1",
            Self::CaseStep => {
                r#"
                SELECT c.project_id
                FROM case_steps cs
                JOIN case_versions cv ON cv.id = cs.case_version_id
                JOIN cases c ON c.id = cv.case_id
                WHERE cs.id = $1
                "#
            }
            Self::Folder => "SELECT project_id FROM folders WHERE id = $1",
            Self::Run => "SELECT project_id FROM runs WHERE id = $1",
            Self::Plan => "SELECT project_id FROM plans WHERE id = $1",
            Self::Milestone => "SELECT project_id FROM milestones WHERE id = $1",
            Self::Requirement => "SELECT project_id FROM requirements WHERE id = $1",
            Self::SharedStep => "SELECT project_id FROM shared_steps WHERE id = $1",
            Self::ConfigGroup => "SELECT project_id FROM configuration_groups WHERE id = $1",
            Self::Webhook => "SELECT project_id FROM webhooks WHERE id = $1",
            Self::Attachment => "SELECT project_id FROM attachments WHERE id = $1",
            Self::Artifact => "SELECT project_id FROM result_artifacts WHERE id = $1",
            Self::Result => {
                r#"
                SELECT r.project_id
                FROM results res
                JOIN tests t ON t.id = res.test_id
                JOIN runs r ON r.id = t.run_id
                WHERE res.id = $1
                "#
            }
            Self::Cluster => "SELECT project_id FROM result_clusters WHERE id = $1",
        }
    }
}

/// Owning project for an entity id (404 when missing).
pub(crate) async fn project_of<'e, E>(ex: E, kind: Owned, id: Uuid) -> AppResult<Uuid>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    sqlx::query_scalar(kind.sql())
        .bind(id)
        .fetch_optional(ex)
        .await?
        .ok_or(crate::error::AppError::NotFound)
}

/// Body / FK ids must belong to the route's project (400 when missing or foreign).
pub(crate) async fn ensure_in_project<'e, E>(
    ex: E,
    kind: Owned,
    id: Uuid,
    project_id: Uuid,
) -> AppResult<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    match project_of(ex, kind, id).await {
        Ok(pid) if pid == project_id => Ok(()),
        Ok(_) | Err(crate::error::AppError::NotFound) => Err(crate::error::AppError::BadRequest(
            format!("{kind:?} not found in project"),
        )),
        Err(e) => Err(e),
    }
}

pub(crate) async fn list_scoped<T>(
    db: &sqlx::PgPool,
    sql: &'static str,
    scope_id: Uuid,
) -> AppResult<Vec<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    Ok(sqlx::query_as(sql).bind(scope_id).fetch_all(db).await?)
}

fn with_mcp(state: AppState, api: Router<AppState>) -> Router {
    api.merge(crate::mcp::router(state.clone()))
        .with_state(state)
}

/// HTTP API used by tests (login is not rate-limited).
pub fn router(state: AppState) -> Router {
    with_mcp(
        state,
        routes()
            .route("/auth/login", post(auth_login))
            .route("/auth/oidc/login", get(crate::oidc::oidc_login)),
    )
}

/// Production API: password and OIDC login are rate-limited per client IP.
pub fn serve_router(state: AppState) -> Router {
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
    with_mcp(
        state,
        routes()
            .route(
                "/auth/login",
                post(auth_login).layer(GovernorLayer::new(limiter.clone())),
            )
            .route(
                "/auth/oidc/login",
                get(crate::oidc::oidc_login).layer(GovernorLayer::new(limiter)),
            ),
    )
}

/// Path templates registered on the API router (without `/api/v1` prefix).
/// Keep in sync with `.route(...)` calls in [`routes`] / [`router_route_methods`].
pub fn router_path_templates() -> &'static [&'static str] {
    &[
        "/health",
        "/auth/login",
        "/auth/oidc/login",
        "/auth/oidc/callback",
        "/auth/me",
        "/auth/tokens",
        "/auth/tokens/{id}",
        "/projects",
        "/projects/{id}",
        "/projects/{project_id}/folders",
        "/folders/{id}",
        "/projects/{project_id}/cases",
        "/cases/{id}",
        "/cases/{id}/versions",
        "/cases/{id}/steps",
        "/projects/{project_id}/shared-steps",
        "/shared-steps/{id}",
        "/projects/{project_id}/runs",
        "/runs/{id}",
        "/runs/{id}/events",
        "/runs/{id}/tests",
        "/runs/{id}/clusters",
        "/clusters/{id}",
        "/clusters/{id}/similar",
        "/clusters/{id}/override",
        "/clusters/{id}/defects",
        "/clusters/{id}/quarantine",
        "/tests/{id}/results",
        "/runs/{id}/results/bulk",
        "/results/{id}",
        "/results/{id}/artifacts",
        "/results/{id}/artifacts/{artifact_id}",
        "/results/{id}/visual/override",
        "/projects/{project_id}/plans",
        "/plans/{id}",
        "/projects/{project_id}/configuration-groups",
        "/configuration-groups/{group_id}/configurations",
        "/projects/{project_id}/milestones",
        "/milestones/{id}",
        "/projects/{project_id}/requirements",
        "/requirements/{id}",
        "/requirements/{id}/cases",
        "/attachments",
        "/attachments/{id}",
        "/projects/{project_id}/reports/summary",
        "/runs/{id}/reports/summary",
        "/search",
        "/projects/{project_id}/webhooks",
        "/webhooks/{id}",
        "/webhooks/{id}/ping",
        "/admin/users",
        "/admin/users/{id}",
        "/imports/testlink-xml",
        "/imports/testrail-csv",
        "/integrations/oidc",
        "/ai/draft-case",
        "/projects/{project_id}/recommend",
    ]
}

/// `(path, METHOD)` pairs registered on the API router (without `/api/v1` prefix).
/// Keep in sync with `.route(...)` calls in [`routes`].
pub fn router_route_methods() -> &'static [(&'static str, &'static str)] {
    &[
        ("/health", "GET"),
        ("/auth/login", "POST"),
        ("/auth/oidc/login", "GET"),
        ("/auth/oidc/callback", "GET"),
        ("/auth/me", "GET"),
        ("/auth/tokens", "GET"),
        ("/auth/tokens", "POST"),
        ("/auth/tokens/{id}", "DELETE"),
        ("/projects", "GET"),
        ("/projects", "POST"),
        ("/projects/{id}", "GET"),
        ("/projects/{id}", "PUT"),
        ("/projects/{id}", "DELETE"),
        ("/projects/{project_id}/folders", "GET"),
        ("/projects/{project_id}/folders", "POST"),
        ("/folders/{id}", "PUT"),
        ("/folders/{id}", "DELETE"),
        ("/projects/{project_id}/cases", "GET"),
        ("/projects/{project_id}/cases", "POST"),
        ("/cases/{id}", "GET"),
        ("/cases/{id}", "PUT"),
        ("/cases/{id}", "DELETE"),
        ("/cases/{id}/versions", "GET"),
        ("/cases/{id}/versions", "POST"),
        ("/cases/{id}/steps", "GET"),
        ("/cases/{id}/steps", "PUT"),
        ("/projects/{project_id}/shared-steps", "GET"),
        ("/projects/{project_id}/shared-steps", "POST"),
        ("/shared-steps/{id}", "GET"),
        ("/shared-steps/{id}", "PUT"),
        ("/shared-steps/{id}", "DELETE"),
        ("/projects/{project_id}/runs", "GET"),
        ("/projects/{project_id}/runs", "POST"),
        ("/runs/{id}", "GET"),
        ("/runs/{id}", "PUT"),
        ("/runs/{id}/events", "GET"),
        ("/runs/{id}/tests", "GET"),
        ("/runs/{id}/clusters", "GET"),
        ("/clusters/{id}", "GET"),
        ("/clusters/{id}/similar", "GET"),
        ("/clusters/{id}/override", "POST"),
        ("/clusters/{id}/defects", "POST"),
        ("/clusters/{id}/quarantine", "POST"),
        ("/tests/{id}/results", "POST"),
        ("/runs/{id}/results/bulk", "POST"),
        ("/results/{id}", "GET"),
        ("/results/{id}/artifacts", "GET"),
        ("/results/{id}/artifacts", "POST"),
        ("/results/{id}/artifacts/{artifact_id}", "GET"),
        ("/results/{id}/artifacts/{artifact_id}", "DELETE"),
        ("/results/{id}/visual/override", "POST"),
        ("/projects/{project_id}/plans", "GET"),
        ("/projects/{project_id}/plans", "POST"),
        ("/plans/{id}", "GET"),
        ("/plans/{id}", "PUT"),
        ("/projects/{project_id}/configuration-groups", "GET"),
        ("/projects/{project_id}/configuration-groups", "POST"),
        ("/configuration-groups/{group_id}/configurations", "GET"),
        ("/configuration-groups/{group_id}/configurations", "POST"),
        ("/projects/{project_id}/milestones", "GET"),
        ("/projects/{project_id}/milestones", "POST"),
        ("/milestones/{id}", "GET"),
        ("/milestones/{id}", "PUT"),
        ("/projects/{project_id}/requirements", "GET"),
        ("/projects/{project_id}/requirements", "POST"),
        ("/requirements/{id}", "GET"),
        ("/requirements/{id}", "PUT"),
        ("/requirements/{id}", "DELETE"),
        ("/requirements/{id}/cases", "POST"),
        ("/requirements/{id}/cases", "DELETE"),
        ("/attachments", "POST"),
        ("/attachments/{id}", "GET"),
        ("/attachments/{id}", "DELETE"),
        ("/projects/{project_id}/reports/summary", "GET"),
        ("/runs/{id}/reports/summary", "GET"),
        ("/search", "GET"),
        ("/projects/{project_id}/webhooks", "GET"),
        ("/projects/{project_id}/webhooks", "POST"),
        ("/webhooks/{id}", "PUT"),
        ("/webhooks/{id}", "DELETE"),
        ("/webhooks/{id}/ping", "POST"),
        ("/admin/users", "GET"),
        ("/admin/users/{id}", "PATCH"),
        ("/imports/testlink-xml", "POST"),
        ("/imports/testrail-csv", "POST"),
        ("/integrations/oidc", "GET"),
        ("/ai/draft-case", "POST"),
        ("/projects/{project_id}/recommend", "POST"),
    ]
}

fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/auth/me", get(auth_me))
        .route("/auth/tokens", get(list_api_tokens).post(create_api_token))
        .route("/auth/tokens/{id}", axum::routing::delete(revoke_api_token))
        .route(
            "/projects",
            get(projects::list_projects).post(projects::create_project),
        )
        .route(
            "/projects/{id}",
            get(projects::get_project)
                .put(projects::update_project)
                .delete(projects::delete_project),
        )
        .route(
            "/projects/{project_id}/folders",
            get(projects::list_folders).post(projects::create_folder),
        )
        .route(
            "/folders/{id}",
            put(projects::update_folder).delete(projects::delete_folder),
        )
        .route(
            "/projects/{project_id}/cases",
            get(cases::list_cases).post(cases::create_case),
        )
        .route(
            "/cases/{id}",
            get(cases::get_case)
                .put(cases::update_case)
                .delete(cases::delete_case),
        )
        .route(
            "/cases/{id}/versions",
            get(cases::list_case_versions).post(cases::create_case_version),
        )
        .route(
            "/cases/{id}/steps",
            get(cases::list_case_steps).put(cases::replace_case_steps),
        )
        .route(
            "/projects/{project_id}/shared-steps",
            get(cases::list_shared_steps).post(cases::create_shared_step),
        )
        .route(
            "/shared-steps/{id}",
            get(cases::get_shared_step)
                .put(cases::update_shared_step)
                .delete(cases::delete_shared_step),
        )
        .route(
            "/projects/{project_id}/runs",
            get(runs::list_runs).post(runs::create_run),
        )
        .route("/runs/{id}", get(runs::get_run).put(runs::update_run))
        .route("/runs/{id}/events", get(runs::run_events_sse))
        .route("/runs/{id}/tests", get(runs::list_tests))
        .route("/runs/{id}/clusters", get(runs::list_run_clusters))
        .route("/clusters/{id}", get(runs::get_cluster))
        .route("/clusters/{id}/similar", get(runs::list_similar_clusters))
        .route(
            "/clusters/{id}/override",
            post(runs::override_cluster_label),
        )
        .route("/clusters/{id}/defects", post(runs::create_cluster_defect))
        .route(
            "/clusters/{id}/quarantine",
            post(runs::create_cluster_quarantine),
        )
        .route("/tests/{id}/results", post(results::create_result))
        .merge(
            Router::new()
                .route(
                    "/runs/{id}/results/bulk",
                    post(results::bulk_ingest_results),
                )
                .layer(DefaultBodyLimit::max(results::MAX_BULK_BODY)),
        )
        .merge(result_evidence_router())
        .route(
            "/projects/{project_id}/plans",
            get(plans::list_plans).post(plans::create_plan),
        )
        .route("/plans/{id}", get(plans::get_plan).put(plans::update_plan))
        .route(
            "/projects/{project_id}/configuration-groups",
            get(plans::list_config_groups).post(plans::create_config_group),
        )
        .route(
            "/configuration-groups/{group_id}/configurations",
            get(plans::list_configurations).post(plans::create_configuration),
        )
        .route(
            "/projects/{project_id}/milestones",
            get(plans::list_milestones).post(plans::create_milestone),
        )
        .route(
            "/milestones/{id}",
            get(plans::get_milestone).put(plans::update_milestone),
        )
        .route(
            "/projects/{project_id}/requirements",
            get(plans::list_requirements).post(plans::create_requirement),
        )
        .route(
            "/requirements/{id}",
            get(plans::get_requirement)
                .put(plans::update_requirement)
                .delete(plans::delete_requirement),
        )
        .route(
            "/requirements/{id}/cases",
            post(plans::link_requirement_cases).delete(plans::unlink_requirement_case),
        )
        .route("/attachments", post(results::upload_attachment))
        .route(
            "/attachments/{id}",
            get(results::download_attachment).delete(results::delete_attachment),
        )
        .route(
            "/projects/{project_id}/reports/summary",
            get(reports::report_summary),
        )
        .route(
            "/runs/{id}/reports/summary",
            get(reports::run_report_summary),
        )
        .route("/search", get(reports::search))
        .route(
            "/projects/{project_id}/webhooks",
            get(reports::list_webhooks).post(reports::create_webhook),
        )
        .route(
            "/webhooks/{id}",
            put(reports::update_webhook).delete(reports::delete_webhook),
        )
        .route("/webhooks/{id}/ping", post(reports::ping_webhook_handler))
        .route("/admin/users", get(admin::list_users))
        .route("/admin/users/{id}", patch(admin::patch_user))
        .route("/imports/testlink-xml", post(admin::import_testlink_xml))
        .route("/imports/testrail-csv", post(admin::import_testrail_csv))
        .route("/integrations/oidc", get(admin::oidc_status))
        .route("/ai/draft-case", post(admin::ai_draft_case))
        .route(
            "/projects/{project_id}/recommend",
            post(cases::recommend_cases),
        )
        .route("/auth/oidc/callback", get(crate::oidc::oidc_callback))
}

fn result_evidence_router() -> Router<AppState> {
    Router::new()
        .route("/results/{id}", get(results::get_result))
        .route(
            "/results/{id}/visual/override",
            post(results::override_visual),
        )
        .route(
            "/results/{id}/artifacts",
            post(results::upload_result_artifact).get(results::list_result_artifacts),
        )
        .route(
            "/results/{id}/artifacts/{artifact_id}",
            get(results::download_result_artifact).delete(results::delete_result_artifact),
        )
        .layer(DefaultBodyLimit::max(results::MAX_ARTIFACT_BODY))
}

#[utoipa::path(get, path = "/api/v1/health", tag = "health", responses((status = 200, description = "OK", body = HealthResponse)))]
pub(crate) async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".into(),
        service: "suitrun".into(),
    })
}

#[utoipa::path(post, path = "/api/v1/auth/login", tag = "auth", request_body = LoginRequest,
    responses( (status = 200, description = "Logged in", body = LoginResponse), (status = 401, description = "Unauthorized", body = crate::error::ErrorBody) ))]
pub(crate) async fn auth_login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> AppResult<Json<LoginResponse>> {
    Ok(Json(login(&state, body).await?))
}

#[utoipa::path(get, path = "/api/v1/auth/me", tag = "auth", security(("bearer" = [])),
    responses((status = 200, description = "Current user", body = AuthUser)))]
pub(crate) async fn auth_me(user: AuthUser) -> Json<AuthUser> {
    Json(user)
}
