use utoipa::OpenApi;

use crate::error::ErrorBody;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Suitrun API",
        version = "0.1.0",
        description = "Open-source test management API — CI-friendly result ingest, scoped tokens, and TMS domain resources."
    ),
    paths(
        crate::api::health,
        crate::api::auth_login,
        crate::api::auth_me,
        crate::auth::create_api_token,
        crate::auth::list_api_tokens,
        crate::auth::revoke_api_token,
        crate::api::projects::list_projects,
        crate::api::projects::create_project,
        crate::api::projects::get_project,
        crate::api::projects::update_project,
        crate::api::projects::delete_project,
        crate::api::projects::list_folders,
        crate::api::projects::create_folder,
        crate::api::projects::update_folder,
        crate::api::projects::delete_folder,
        crate::api::cases::list_cases,
        crate::api::cases::create_case,
        crate::api::cases::get_case,
        crate::api::cases::update_case,
        crate::api::cases::delete_case,
        crate::api::cases::list_case_versions,
        crate::api::cases::create_case_version,
        crate::api::cases::list_case_steps,
        crate::api::cases::replace_case_steps,
        crate::api::cases::list_shared_steps,
        crate::api::cases::create_shared_step,
        crate::api::cases::get_shared_step,
        crate::api::cases::update_shared_step,
        crate::api::cases::delete_shared_step,
        crate::api::runs::list_runs,
        crate::api::runs::create_run,
        crate::api::runs::get_run,
        crate::api::runs::update_run,
        crate::api::runs::run_events_sse,
        crate::api::runs::list_tests,
        crate::api::runs::list_run_clusters,
        crate::api::runs::get_cluster,
        crate::api::results::create_result,
        crate::api::results::get_result,
        crate::api::results::bulk_ingest_results,
        crate::api::results::list_result_artifacts,
        crate::api::results::upload_result_artifact,
        crate::api::results::download_result_artifact,
        crate::api::results::delete_result_artifact,
        crate::api::results::upload_attachment,
        crate::api::results::download_attachment,
        crate::api::results::delete_attachment,
        crate::api::plans::list_plans,
        crate::api::plans::create_plan,
        crate::api::plans::get_plan,
        crate::api::plans::update_plan,
        crate::api::plans::list_config_groups,
        crate::api::plans::create_config_group,
        crate::api::plans::list_configurations,
        crate::api::plans::create_configuration,
        crate::api::plans::list_milestones,
        crate::api::plans::create_milestone,
        crate::api::plans::get_milestone,
        crate::api::plans::update_milestone,
        crate::api::plans::list_requirements,
        crate::api::plans::create_requirement,
        crate::api::plans::get_requirement,
        crate::api::plans::update_requirement,
        crate::api::plans::delete_requirement,
        crate::api::plans::link_requirement_cases,
        crate::api::plans::unlink_requirement_case,
        crate::api::reports::report_summary,
        crate::api::reports::run_report_summary,
        crate::api::reports::search,
        crate::api::reports::list_webhooks,
        crate::api::reports::create_webhook,
        crate::api::reports::update_webhook,
        crate::api::reports::delete_webhook,
        crate::api::reports::ping_webhook_handler,
        crate::api::admin::list_users,
        crate::api::admin::import_testlink_xml,
        crate::api::admin::import_testrail_csv,
        crate::api::admin::oidc_status,
        crate::api::admin::saml_docs,
        crate::api::admin::ai_draft_case,
        crate::api::admin::mcp_tools,
        crate::api::admin::mcp_call,
    ),
    components(schemas(
        HealthResponse,
        BulkIngestResponse,
        CreatedResultRef,
        UnmatchedItem,
        ErrorBody,
    )),
    tags(
        (name = "health", description = "Liveness"),
        (name = "auth", description = "Authentication and API tokens"),
        (name = "projects", description = "Projects"),
        (name = "folders", description = "Case folders"),
        (name = "cases", description = "Test cases"),
        (name = "shared-steps", description = "Shared steps"),
        (name = "runs", description = "Test runs and results"),
        (name = "triage", description = "Failure clusters and flake stats"),
        (name = "plans", description = "Test plans"),
        (name = "configurations", description = "Configuration groups"),
        (name = "milestones", description = "Milestones"),
        (name = "requirements", description = "Requirements"),
        (name = "attachments", description = "Case and step file attachments"),
        (name = "artifacts", description = "Per-result evidence files"),
        (name = "reports", description = "Reports"),
        (name = "webhooks", description = "Webhooks"),
        (name = "search", description = "Search"),
        (name = "admin", description = "Administration"),
        (name = "imports", description = "Case imports"),
        (name = "integrations", description = "SSO and identity integrations"),
        (name = "ai", description = "AI helpers"),
        (name = "mcp", description = "MCP tool bridge"),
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

#[cfg(test)]
mod routes_test {
    use super::ApiDoc;
    use crate::api::router_path_templates;
    use std::collections::BTreeSet;
    use utoipa::OpenApi;

    #[test]
    fn openapi_documents_every_router_path() {
        let spec = ApiDoc::openapi();
        let openapi_paths: BTreeSet<&str> = spec.paths.paths.keys().map(|p| p.as_str()).collect();
        let router: BTreeSet<String> = router_path_templates()
            .iter()
            .map(|p| format!("/api/v1{p}"))
            .collect();
        let missing: Vec<_> = router
            .iter()
            .filter(|p| !openapi_paths.contains(p.as_str()))
            .cloned()
            .collect();
        let orphans: Vec<_> = openapi_paths
            .iter()
            .filter(|p| !router.contains(**p))
            .copied()
            .collect();
        assert!(
            missing.is_empty(),
            "router paths missing from OpenAPI: {missing:?}"
        );
        assert!(
            orphans.is_empty(),
            "OpenAPI paths not in router: {orphans:?}"
        );
    }
}
