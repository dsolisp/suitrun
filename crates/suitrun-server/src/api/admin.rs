use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::cases::{list_cases_json, ListCasesQuery};
use super::common::ListQuery;
use super::projects::list_projects_json;
use super::runs::list_runs_json;
use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/users", get(list_users))
        .route("/integrations/oidc", get(oidc_status))
        .route("/docs/saml", get(saml_docs))
        .route("/ai/draft-case", post(ai_draft_case))
        .route("/mcp/tools", get(mcp_tools))
        .route("/mcp/call", post(mcp_call))
}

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
        "list_projects" => Ok(Json(list_projects_json(&state).await?)),
        "list_cases" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            Ok(Json(
                list_cases_json(
                    &state,
                    project_id,
                    ListCasesQuery {
                        folder_id: None,
                        limit: Some(50),
                        offset: Some(0),
                    },
                )
                .await?,
            ))
        }
        "list_runs" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            Ok(Json(
                list_runs_json(
                    &state,
                    project_id,
                    ListQuery {
                        limit: 50,
                        offset: 0,
                    },
                )
                .await?,
            ))
        }
        other => Err(AppError::BadRequest(format!("unknown tool: {other}"))),
    }
}


