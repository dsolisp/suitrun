//! Stateless MCP 2026-07-28 Streamable HTTP server (rmcp).

use axum::http::Request;
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::Router;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler};
use serde::Deserialize;
use uuid::Uuid;

use crate::api::{cases, plans, projects, runs, ListQuery};
use crate::auth::AuthUser;
use crate::error::AppError;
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
        Parameters(page): Parameters<ListQuery>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(projects::projects_list(&self.state, page).await?)
    }

    #[tool(description = "Find cases by text or folder (bounded)")]
    async fn find_cases(
        &self,
        Parameters(args): Parameters<FindCasesArgs>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(cases::cases_list(&self.state, args.project_id, args.query).await?)
    }

    #[tool(description = "List runs in a project (paginated)")]
    async fn list_runs(
        &self,
        Parameters(args): Parameters<ProjectIdPage>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(runs::runs_list(&self.state, args.project_id, args.page).await?)
    }

    #[tool(description = "Get one run by id")]
    async fn get_run(
        &self,
        Parameters(args): Parameters<RunIdArgs>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(runs::run_get(&self.state, args.run_id).await?)
    }

    #[tool(description = "List failure clusters for a run (effective labels)")]
    async fn list_clusters(
        &self,
        Parameters(args): Parameters<RunIdPage>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(runs::clusters_list(&self.state, args.run_id, args.page).await?)
    }

    #[tool(description = "List flaky-candidate clusters in a project")]
    async fn flaky_tests(
        &self,
        Parameters(args): Parameters<ProjectIdPage>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(runs::flaky_clusters(&self.state, args.project_id, args.page).await?)
    }

    #[tool(description = "Requirement coverage: linked case counts via requirement_cases")]
    async fn get_requirement_coverage(
        &self,
        Parameters(args): Parameters<ProjectIdArgs>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(plans::requirement_coverage(&self.state, args.project_id).await?)
    }

    #[tool(
        description = "Shadow-mode: rank Suitrun cases for a changed-file list (reasons + optional recall)"
    )]
    async fn recommend_cases_for_diff(
        &self,
        Parameters(args): Parameters<RecommendArgs>,
    ) -> Result<CallToolResult, McpError> {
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
        Parameters(args): Parameters<SimilarFailuresArgs>,
    ) -> Result<CallToolResult, McpError> {
        json_ok(runs::similar_list(&self.state, args.cluster_id, args.limit).await?)
    }
}

#[tool_handler]
impl ServerHandler for SuitrunMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("suitrun", env!("CARGO_PKG_VERSION")))
            .with_protocol_version(ProtocolVersion::V_2026_07_28)
            .with_instructions("Read-only Suitrun tools.".to_string())
    }

    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }
}

async fn auth_middleware(
    user: AuthUser,
    request: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, AppError> {
    user.require("cases.view")?;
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
