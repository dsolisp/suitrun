#![allow(dead_code)]

use utoipa::OpenApi;

use crate::api::{
    BulkResultItem, BulkResults, CaseStepInput, ClusterDetail, ClusterMemberRecord, ClusterRecord,
    CreateResult, RawFailure, ResultArtifactRecord, ResultRecord,
};
use crate::auth::{
    ApiTokenInfo, AuthUser, CreateApiTokenRequest, CreateApiTokenResponse, LoginRequest,
    LoginResponse,
};
use crate::error::ErrorBody;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Suitrun API",
        version = "0.1.0",
        description = "Open-source test management API — CI-friendly result ingest, scoped tokens, and TMS domain resources."
    ),
    paths(
        health_doc,
        auth_login_doc,
        auth_me_doc,
        create_token_doc,
        list_tokens_doc,
        revoke_token_doc,
        list_projects_doc,
        create_project_doc,
        list_cases_doc,
        create_case_doc,
        get_case_doc,
        replace_steps_doc,
        list_runs_doc,
        create_run_doc,
        list_tests_doc,
        create_result_doc,
        get_result_doc,
        bulk_results_doc,
        list_run_clusters_doc,
        get_cluster_doc,
        list_result_artifacts_doc,
        upload_result_artifact_doc,
        download_result_artifact_doc,
        delete_result_artifact_doc,
        list_plans_doc,
        create_plan_doc,
        list_milestones_doc,
        list_requirements_doc,
        upload_attachment_doc,
        report_summary_doc,
        list_webhooks_doc,
        ping_webhook_doc,
        search_doc,
    ),
    components(schemas(
        LoginRequest,
        LoginResponse,
        AuthUser,
        CreateApiTokenRequest,
        CreateApiTokenResponse,
        ApiTokenInfo,
        HealthResponse,
        ProjectBody,
        CaseBody,
        RunBody,
        CaseStepInput,
        CreateResult,
        RawFailure,
        ResultRecord,
        ResultArtifactRecord,
        ClusterRecord,
        ClusterMemberRecord,
        ClusterDetail,
        BulkResultItem,
        BulkResults,
        BulkIngestResponse,
        CreatedResultRef,
        UnmatchedItem,
        SearchResponse,
        ErrorBody,
        PageMeta,
    )),
    tags(
        (name = "health", description = "Liveness"),
        (name = "auth", description = "Authentication and API tokens"),
        (name = "projects", description = "Projects"),
        (name = "cases", description = "Test cases"),
        (name = "runs", description = "Test runs and results"),
        (name = "triage", description = "Failure clusters and flake stats"),
        (name = "plans", description = "Test plans"),
        (name = "milestones", description = "Milestones"),
        (name = "requirements", description = "Requirements"),
        (name = "attachments", description = "Case and step file attachments"),
        (name = "artifacts", description = "Per-result evidence files"),
        (name = "reports", description = "Reports"),
        (name = "webhooks", description = "Webhooks"),
        (name = "search", description = "Search"),
    ),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;

struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer",
                utoipa::openapi::security::SecurityScheme::Http(
                    utoipa::openapi::security::HttpBuilder::new()
                        .scheme(utoipa::openapi::security::HttpAuthScheme::Bearer)
                        .bearer_format("API token or session")
                        .build(),
                ),
            )
        }
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
}

#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct ProjectBody {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct CaseBody {
    pub folder_id: uuid::Uuid,
    pub title: String,
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub steps: Vec<CaseStepInput>,
}

#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct RunBody {
    pub name: String,
    #[serde(default)]
    pub case_ids: Vec<uuid::Uuid>,
    #[serde(default)]
    pub include_all: bool,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct SearchResponse {
    pub query: String,
    pub results: Vec<serde_json::Value>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct PageMeta {
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct UnmatchedItem {
    pub index: i32,
    pub key: Option<String>,
    pub reason: String,
}

/// One result row inserted by bulk ingest. Empty when `dry_run` is true.
#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct CreatedResultRef {
    /// Index into the request `results` array.
    pub index: i32,
    pub result_id: uuid::Uuid,
    /// External key of the matched case.
    pub key: String,
}

#[derive(serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct BulkIngestResponse {
    pub created: i32,
    pub matched: i32,
    pub unmatched: Vec<UnmatchedItem>,
    pub errors: Vec<serde_json::Value>,
    pub dry_run: bool,
    pub r#match: String,
    /// Ids created by this call, in request order. Empty on dry-run.
    /// Clients use `index` to attach artifacts that belonged to that input row.
    pub created_results: Vec<CreatedResultRef>,
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    tag = "health",
    responses((status = 200, description = "OK", body = HealthResponse))
)]
async fn health_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in", body = LoginResponse),
        (status = 401, description = "Unauthorized", body = ErrorBody)
    )
)]
async fn auth_login_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    tag = "auth",
    security(("bearer" = [])),
    responses((status = 200, description = "Current user", body = AuthUser))
)]
async fn auth_me_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/tokens",
    tag = "auth",
    security(("bearer" = [])),
    request_body = CreateApiTokenRequest,
    responses(
        (status = 201, description = "Token created (secret shown once)", body = CreateApiTokenResponse),
        (status = 400, description = "Bad request", body = ErrorBody),
        (status = 403, description = "Forbidden", body = ErrorBody)
    )
)]
async fn create_token_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/auth/tokens",
    tag = "auth",
    security(("bearer" = [])),
    responses((status = 200, description = "Own tokens", body = Vec<ApiTokenInfo>))
)]
async fn list_tokens_doc() {}

#[utoipa::path(
    delete,
    path = "/api/v1/auth/tokens/{id}",
    tag = "auth",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Token id")),
    responses(
        (status = 204, description = "Revoked"),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
async fn revoke_token_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects",
    tag = "projects",
    security(("bearer" = [])),
    responses((status = 200, description = "Project list"))
)]
async fn list_projects_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/projects",
    tag = "projects",
    security(("bearer" = [])),
    request_body = ProjectBody,
    responses((status = 201, description = "Created"))
)]
async fn create_project_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/cases",
    tag = "cases",
    security(("bearer" = [])),
    params(
        ("project_id" = uuid::Uuid, Path, description = "Project id"),
        ("limit" = Option<i64>, Query, description = "Page size (max 200)"),
        ("offset" = Option<i64>, Query, description = "Offset"),
        ("folder_id" = Option<uuid::Uuid>, Query, description = "Folder filter")
    ),
    responses((status = 200, description = "Paginated cases"))
)]
async fn list_cases_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{project_id}/cases",
    tag = "cases",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path, description = "Project id")),
    request_body = CaseBody,
    responses((status = 201, description = "Created"))
)]
async fn create_case_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/cases/{id}",
    tag = "cases",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Case id")),
    responses((status = 200, description = "Case detail"))
)]
async fn get_case_doc() {}

#[utoipa::path(
    put,
    path = "/api/v1/cases/{id}/steps",
    tag = "cases",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Case id")),
    request_body = Vec<CaseStepInput>,
    responses((status = 200, description = "Steps replaced"))
)]
async fn replace_steps_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/runs",
    tag = "runs",
    security(("bearer" = [])),
    params(
        ("project_id" = uuid::Uuid, Path, description = "Project id"),
        ("limit" = Option<i64>, Query, description = "Page size"),
        ("offset" = Option<i64>, Query, description = "Offset")
    ),
    responses((status = 200, description = "Paginated runs"))
)]
async fn list_runs_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{project_id}/runs",
    tag = "runs",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path, description = "Project id")),
    request_body = RunBody,
    responses((status = 201, description = "Created"))
)]
async fn create_run_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/tests",
    tag = "runs",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Run id")),
    responses((status = 200, description = "Tests in run"))
)]
async fn list_tests_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/tests/{id}/results",
    tag = "runs",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Test id")),
    request_body = CreateResult,
    responses(
        (status = 201, description = "Result recorded", body = ResultRecord),
        (status = 400, description = "Invalid evidence", body = ErrorBody)
    )
)]
async fn create_result_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/results/{id}",
    tag = "runs",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Result id")),
    responses(
        (status = 200, description = "Result", body = ResultRecord),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
async fn get_result_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/results/{id}/artifacts",
    tag = "artifacts",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Result id")),
    responses(
        (status = 200, description = "Artifacts for the result", body = Vec<ResultArtifactRecord>),
        (status = 404, description = "Result not found", body = ErrorBody)
    )
)]
async fn list_result_artifacts_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/results/{id}/artifacts",
    tag = "artifacts",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Result id")),
    responses(
        (status = 201, description = "Uploaded. Multipart fields: kind (screenshot | trace | video | log | other) and file. Maximum file size is 64 MiB.", body = ResultArtifactRecord),
        (status = 400, description = "Invalid kind or empty file", body = ErrorBody),
        (status = 404, description = "Result not found", body = ErrorBody)
    )
)]
async fn upload_result_artifact_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/results/{id}/artifacts/{artifact_id}",
    tag = "artifacts",
    security(("bearer" = [])),
    params(
        ("id" = uuid::Uuid, Path, description = "Result id"),
        ("artifact_id" = uuid::Uuid, Path, description = "Artifact id")
    ),
    responses(
        (status = 200, description = "Artifact bytes"),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
async fn download_result_artifact_doc() {}

#[utoipa::path(
    delete,
    path = "/api/v1/results/{id}/artifacts/{artifact_id}",
    tag = "artifacts",
    security(("bearer" = [])),
    params(
        ("id" = uuid::Uuid, Path, description = "Result id"),
        ("artifact_id" = uuid::Uuid, Path, description = "Artifact id")
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
async fn delete_result_artifact_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/results/bulk",
    tag = "runs",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Run id")),
    request_body = BulkResults,
    responses(
        (status = 200, description = "Bulk ingest summary", body = BulkIngestResponse),
        (status = 409, description = "Idempotency conflict", body = ErrorBody)
    )
)]
async fn bulk_results_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/clusters",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Run id")),
    responses(
        (status = 200, description = "Clusters for the run", body = Vec<ClusterRecord>),
        (status = 404, description = "Run not found", body = ErrorBody)
    )
)]
async fn list_run_clusters_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/clusters/{id}",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path, description = "Cluster id")),
    responses(
        (status = 200, description = "Cluster with members", body = ClusterDetail),
        (status = 404, description = "Not found", body = ErrorBody)
    )
)]
async fn get_cluster_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/plans",
    tag = "plans",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Plans"))
)]
async fn list_plans_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{project_id}/plans",
    tag = "plans",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 201, description = "Created"))
)]
async fn create_plan_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/milestones",
    tag = "milestones",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Milestones"))
)]
async fn list_milestones_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/requirements",
    tag = "requirements",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Requirements"))
)]
async fn list_requirements_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/attachments",
    tag = "attachments",
    security(("bearer" = [])),
    responses((status = 201, description = "Uploaded — multipart owner_type, owner_id, project_id, file"))
)]
async fn upload_attachment_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/reports/summary",
    tag = "reports",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Summary"))
)]
async fn report_summary_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/webhooks",
    tag = "webhooks",
    security(("bearer" = [])),
    params(("project_id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Webhooks"))
)]
async fn list_webhooks_doc() {}

#[utoipa::path(
    post,
    path = "/api/v1/webhooks/{id}/ping",
    tag = "webhooks",
    security(("bearer" = [])),
    params(("id" = uuid::Uuid, Path)),
    responses((status = 200, description = "Ping dispatched"))
)]
async fn ping_webhook_doc() {}

#[utoipa::path(
    get,
    path = "/api/v1/search",
    tag = "search",
    security(("bearer" = [])),
    params(("q" = String, Query, description = "Search query")),
    responses((status = 200, description = "Results", body = SearchResponse))
)]
async fn search_doc() {}

/// Mount Swagger UI at `/docs` and OpenAPI JSON at `/api-docs/openapi.json`.
pub fn swagger_router<S>() -> axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    use utoipa_swagger_ui::SwaggerUi;
    axum::Router::new()
        .merge(SwaggerUi::new("/docs").url("/api-docs/openapi.json", ApiDoc::openapi()))
}

/// Serialize the OpenAPI document to pretty JSON.
pub fn openapi_json() -> String {
    ApiDoc::openapi()
        .to_pretty_json()
        .expect("openapi serialize")
}
