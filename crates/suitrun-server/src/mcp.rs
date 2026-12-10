//! Stateless MCP 2026-07-28 Streamable HTTP server (rmcp).
//! Thin adapter over shared API/service functions — no duplicated SQL.

use axum::http::request::Parts;
use axum::http::Request;
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::Router;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler};
use serde::Deserialize;
use suitrun_api_types::BulkResults;
use uuid::Uuid;

use crate::api::{cases, plans, projects, results, runs, ListQuery, Page};
use crate::auth::AuthUser;
use crate::error::AppError;
use crate::labeling::{self, Label};
use crate::state::AppState;

#[derive(Clone)]
pub struct SuitrunMcp {
    state: AppState,
    #[allow(dead_code)] // read by #[tool_handler]
    tool_router: ToolRouter<Self>,
}

fn json_ok(value: impl serde::Serialize) -> Result<CallToolResult, McpError> {
    let text =
        serde_json::to_string(&value).map_err(|e| McpError::internal_error(e.to_string(), None))?;
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

fn user_from_parts(parts: &Parts) -> Result<AuthUser, McpError> {
    parts
        .extensions
        .get::<AuthUser>()
        .cloned()
        .ok_or_else(|| McpError::internal_error("mcp auth context missing".to_string(), None))
}

impl From<AppError> for McpError {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Forbidden => McpError::invalid_request("forbidden: missing scope", None),
            AppError::Unauthorized => McpError::invalid_request("unauthorized", None),
            AppError::NotFound => McpError::invalid_params("not found", None),
            AppError::BadRequest(d) => McpError::invalid_params(d, None),
            other => McpError::internal_error(other.to_string(), None),
        }
    }
}

/// Permission string for a tools/call name. Unknown tools keep the baseline `cases.view`.
fn tool_permission(name: &str) -> &'static str {
    match name {
        "report_results" => "results.edit",
        "suggest_cluster_label" | "suggest_cluster_defect" | "suggest_cluster_quarantine" => {
            "cases.edit"
        }
        _ => "cases.view",
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FindCasesArgs {
    project_id: Uuid,
    #[serde(flatten)]
    query: cases::ListCasesQuery,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProjectIdPage {
    project_id: Uuid,
    #[serde(flatten)]
    page: ListQuery,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RunIdArgs {
    run_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RunIdPage {
    run_id: Uuid,
    #[serde(flatten)]
    page: ListQuery,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProjectIdArgs {
    project_id: Uuid,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RecommendArgs {
    project_id: Uuid,
    changed_files: Vec<String>,
    #[serde(default)]
    run_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SimilarFailuresArgs {
    cluster_id: Uuid,
    #[serde(default = "default_similar_limit")]
    limit: i64,
}

fn default_similar_limit() -> i64 {
    10
}

#[derive(Debug, serde::Serialize)]
struct TriageRunSummary {
    run: runs::Run,
    clusters: Page<runs::ClusterRecord>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ReportResultsArgs {
    run_id: Uuid,
    #[serde(flatten)]
    body: BulkResults,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SuggestLabelArgs {
    cluster_id: Uuid,
    label: Label,
    #[serde(default)]
    rationale: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SuggestDefectArgs {
    cluster_id: Uuid,
    url: String,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SuggestQuarantineArgs {
    cluster_id: Uuid,
    #[serde(default)]
    reason: String,
}

#[tool_router]
impl SuitrunMcp {
    fn new(state: AppState) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(description = "List Suitrun projects (paginated)")]
    async fn list_projects(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(page): Parameters<ListQuery>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        json_ok(projects::projects_list(&self.state, page, user.token_project_id).await?)
    }

    #[tool(description = "Find cases by text or folder (bounded)")]
    async fn find_cases(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<FindCasesArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        user.require_project(args.project_id)?;
        json_ok(cases::cases_list(&self.state, args.project_id, args.query).await?)
    }

    #[tool(description = "List runs in a project (paginated)")]
    async fn list_runs(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ProjectIdPage>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        user.require_project(args.project_id)?;
        json_ok(runs::runs_list(&self.state, args.project_id, args.page).await?)
    }

    #[tool(description = "Get one run by id")]
    async fn get_run(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RunIdArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let run = runs::run_get(&self.state, args.run_id).await?;
        user.require_project(run.project_id)?;
        json_ok(run)
    }

    #[tool(description = "List failure clusters for a run (effective labels)")]
    async fn list_clusters(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RunIdPage>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let project_id = crate::api::project_of_run(&self.state.db, args.run_id).await?;
        user.require_project(project_id)?;
        json_ok(runs::clusters_list(&self.state, args.run_id, args.page).await?)
    }

    #[tool(
        description = "Triage summary: run record plus clusters (effective label, evidence, flake stats)"
    )]
    async fn triage_run(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RunIdPage>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let run = runs::run_get(&self.state, args.run_id).await?;
        user.require_project(run.project_id)?;
        let clusters = runs::clusters_list(&self.state, args.run_id, args.page).await?;
        json_ok(TriageRunSummary { run, clusters })
    }

    #[tool(description = "List flaky-candidate clusters in a project")]
    async fn flaky_tests(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ProjectIdPage>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        user.require_project(args.project_id)?;
        json_ok(runs::flaky_clusters(&self.state, args.project_id, args.page).await?)
    }

    #[tool(description = "Requirement coverage: linked case counts via requirement_cases")]
    async fn get_requirement_coverage(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ProjectIdArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        user.require_project(args.project_id)?;
        json_ok(plans::requirement_coverage(&self.state, args.project_id).await?)
    }

    #[tool(
        description = "Shadow-mode: rank Suitrun cases for a changed-file list (reasons + optional recall)"
    )]
    async fn recommend_cases_for_diff(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RecommendArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        user.require_project(args.project_id)?;
        json_ok(
            crate::recommend::recommend(
                &self.state,
                args.project_id,
                &args.changed_files,
                args.run_id,
            )
            .await?,
        )
    }

    #[tool(
        description = "Suggest similar failure clusters by embedding (AI on). Empty + disabled when AI is off; never merges clusters."
    )]
    async fn similar_failures(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SimilarFailuresArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let project_id = labeling::cluster_project_id(&self.state.db, args.cluster_id).await?;
        user.require_project(project_id)?;
        json_ok(runs::similar_list(&self.state, args.cluster_id, args.limit).await?)
    }

    #[tool(
        description = "Report results to a run (same path as REST/CLI bulk ingest). Requires results.write."
    )]
    async fn report_results(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ReportResultsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        json_ok(
            results::ingest_bulk(
                &self.state,
                &user,
                args.run_id,
                args.body,
                args.idempotency_key.as_deref(),
            )
            .await?,
        )
    }

    #[tool(
        description = "Draft cluster label (shadow; not effective). Person approves via override. Never final."
    )]
    async fn suggest_cluster_label(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SuggestLabelArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let project_id = labeling::cluster_project_id(&self.state.db, args.cluster_id).await?;
        user.require_project(project_id)?;
        let label_id = labeling::suggest_label(
            &self.state.db,
            args.cluster_id,
            user.id,
            args.label,
            &args.rationale,
        )
        .await?;
        json_ok(serde_json::json!({
            "label_id": label_id,
            "cluster_id": args.cluster_id,
            "label": args.label,
            "shadow": true,
        }))
    }

    #[tool(
        description = "Draft defect URL for a cluster (suggestion table only). Person records result_defects to approve."
    )]
    async fn suggest_cluster_defect(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SuggestDefectArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let project_id = labeling::cluster_project_id(&self.state.db, args.cluster_id).await?;
        user.require_project(project_id)?;
        json_ok(
            runs::suggest_defect(
                &self.state,
                user.id,
                args.cluster_id,
                &args.url,
                &args.title,
            )
            .await?,
        )
    }

    #[tool(
        description = "Quarantine suggestion for a cluster (recommendation only; never changes result status)."
    )]
    async fn suggest_cluster_quarantine(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SuggestQuarantineArgs>,
    ) -> Result<CallToolResult, McpError> {
        let user = user_from_parts(&parts)?;
        let project_id = labeling::cluster_project_id(&self.state.db, args.cluster_id).await?;
        user.require_project(project_id)?;
        json_ok(
            runs::suggest_quarantine(&self.state, user.id, args.cluster_id, &args.reason).await?,
        )
    }
}

#[tool_handler]
impl ServerHandler for SuitrunMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("suitrun", env!("CARGO_PKG_VERSION")))
            .with_protocol_version(ProtocolVersion::V_2026_07_28)
            .with_instructions(
                "Suitrun MCP: read tools plus report_results and draft-only triage suggestions."
                    .to_string(),
            )
    }

    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }
}

async fn auth_middleware(
    user: AuthUser,
    mut request: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, AppError> {
    // Baseline for discover / tools/list.
    user.require("cases.view")?;
    // rmcp validates Mcp-Method/Mcp-Name against the JSON-RPC body before
    // dispatch (HTTP 400 on missing/mismatch). Safe to gate scopes on headers.
    let method = request
        .headers()
        .get("mcp-method")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if method == "tools/call" {
        let name = request
            .headers()
            .get("mcp-name")
            .and_then(|v| v.to_str().ok())
            .ok_or(AppError::BadRequest(
                "missing required Mcp-Name header for tools/call".into(),
            ))?;
        user.require(tool_permission(name))?;
    }
    // Tools read AuthUser from Parts.extensions (rmcp injects HTTP Parts).
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

/// Streamable HTTP MCP at `/mcp` (full URL `/api/v1/mcp` when nested).
pub fn router(state: AppState) -> Router<AppState> {
    let service = StreamableHttpService::new(
        {
            let state = state.clone();
            move || Ok(SuitrunMcp::new(state.clone()))
        },
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true),
    );
    Router::new()
        .route_service("/mcp", service)
        .layer(from_fn_with_state(state, auth_middleware))
}
