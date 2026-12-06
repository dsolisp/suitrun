//! Stateless MCP 2026-07-28 Streamable HTTP server (rmcp).

use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{Request, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::Router;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{
    schemars, tool, tool_handler, tool_router, ErrorData as McpError, RoleServer, ServerHandler,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::api::{cases, plans, projects, runs, ListQuery};
use crate::auth::{user_from_bearer, AuthUser};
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

fn map_err(e: AppError) -> McpError {
    match e {
        AppError::Forbidden => McpError::invalid_request("forbidden: missing scope", None),
        AppError::Unauthorized => McpError::invalid_request("unauthorized", None),
        AppError::NotFound => McpError::invalid_params("not found", None),
        AppError::BadRequest(d) => McpError::invalid_params(d, None),
        other => McpError::internal_error(other.to_string(), None),
    }
}

fn user_from_ctx(ctx: &RequestContext<RoleServer>) -> Result<&AuthUser, McpError> {
    ctx.extensions
        .get::<Parts>()
        .and_then(|p| p.extensions.get::<AuthUser>())
        .ok_or_else(|| McpError::invalid_request("unauthorized", None))
}

fn page_q(limit: Option<i64>, offset: Option<i64>) -> ListQuery {
    ListQuery {
        limit: limit.unwrap_or(50),
        offset: offset.unwrap_or(0),
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProjectPage {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn parse_uuid(raw: &str) -> Result<Uuid, McpError> {
    Uuid::parse_str(raw.trim()).map_err(|_| McpError::invalid_params("invalid uuid", None))
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FindCasesArgs {
    /// Project UUID
    project_id: String,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    external_key: Option<String>,
    /// Folder UUID
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProjectScopedPage {
    /// Project UUID
    project_id: String,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RunIdArgs {
    /// Run UUID
    run_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ListClustersArgs {
    /// Run UUID
    run_id: String,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ProjectIdArgs {
    /// Project UUID
    project_id: String,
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
        Parameters(args): Parameters<ProjectPage>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            projects::projects_list(&self.state, page_q(args.limit, args.offset))
                .await
                .map_err(map_err)?,
        )
    }

    #[tool(description = "Find cases by text, external_key, or folder (bounded)")]
    async fn find_cases(
        &self,
        Parameters(args): Parameters<FindCasesArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        let project_id = parse_uuid(&args.project_id)?;
        let folder_id = args.folder_id.as_deref().map(parse_uuid).transpose()?;
        json_ok(
            cases::cases_list(
                &self.state,
                project_id,
                cases::ListCasesQuery {
                    folder_id,
                    q: args.q,
                    external_key: args.external_key,
                    limit: args.limit.unwrap_or(50),
                    offset: args.offset.unwrap_or(0),
                },
            )
            .await
            .map_err(map_err)?,
        )
    }

    #[tool(description = "List runs in a project (paginated)")]
    async fn list_runs(
        &self,
        Parameters(args): Parameters<ProjectScopedPage>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            runs::runs_list(
                &self.state,
                parse_uuid(&args.project_id)?,
                page_q(args.limit, args.offset),
            )
            .await
            .map_err(map_err)?,
        )
    }

    #[tool(description = "Get one run by id")]
    async fn get_run(
        &self,
        Parameters(args): Parameters<RunIdArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            runs::run_get(&self.state, parse_uuid(&args.run_id)?)
                .await
                .map_err(map_err)?,
        )
    }

    #[tool(description = "List failure clusters for a run (effective labels)")]
    async fn list_clusters(
        &self,
        Parameters(args): Parameters<ListClustersArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            runs::clusters_list(
                &self.state,
                parse_uuid(&args.run_id)?,
                page_q(args.limit, args.offset),
            )
            .await
            .map_err(map_err)?,
        )
    }

    #[tool(description = "List flaky-candidate clusters in a project")]
    async fn flaky_tests(
        &self,
        Parameters(args): Parameters<ProjectScopedPage>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            runs::flaky_clusters(
                &self.state,
                parse_uuid(&args.project_id)?,
                page_q(args.limit, args.offset),
            )
            .await
            .map_err(map_err)?,
        )
    }

    #[tool(description = "Requirement coverage: linked case counts via requirement_cases")]
    async fn get_requirement_coverage(
        &self,
        Parameters(args): Parameters<ProjectIdArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        user_from_ctx(&ctx)?
            .require("cases.view")
            .map_err(map_err)?;
        json_ok(
            plans::requirement_coverage(&self.state, parse_uuid(&args.project_id)?)
                .await
                .map_err(map_err)?,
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
                "Read-only Suitrun tools. Writes are deferred (draft-only, not in this build)."
                    .to_string(),
            )
    }

    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }
}

async fn auth_middleware(
    State(state): State<AppState>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let user = user_from_bearer(&state, auth)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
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
