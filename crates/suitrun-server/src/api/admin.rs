use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, UsersManage};
use chrono::Utc;
use serde::Deserialize;

use super::cases::{insert_case, CaseStepInput, CreateCase};
use crate::imports::{parse_testlink_xml, parse_testrail_csv};

#[derive(Debug, Deserialize)]
pub(crate) struct ImportBody {
    project_id: Uuid,
    folder_id: Option<Uuid>,
    content: String,
}

pub(crate) async fn ensure_import_folder(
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

pub(crate) async fn import_cases_into_project(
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
        match insert_case(state, user.id, project_id, &create).await {
            Ok(v) => {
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

pub(crate) async fn import_testlink_xml(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    let cases = parse_testlink_xml(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

pub(crate) async fn import_testrail_csv(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

pub(crate) async fn list_users(State(state): State<AppState>, _user: UsersManage) -> AppResult<Json<Value>> {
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

pub(crate) async fn oidc_status(State(state): State<AppState>) -> Json<Value> {
    let enabled = state.config.oidc_issuer.is_some() && state.config.oidc_client_id.is_some();
    Json(json!({
        "enabled": enabled,
        "issuer": state.config.oidc_issuer,
        "client_id": state.config.oidc_client_id,
    }))
}

pub(crate) async fn saml_docs() -> Json<Value> {
    Json(json!({
        "status": "planned",
        "docs": "https://docs.suitrun.dev/integrations/saml",
        "message": "SAML SSO is documented; enable via enterprise config when available."
    }))
}

#[derive(Debug, Deserialize)]
pub(crate) struct AiDraftRequest {
    title: String,
    #[serde(default)]
    context: String,
}

pub(crate) async fn ai_draft_case(_user: CasesEdit, Json(body): Json<AiDraftRequest>) -> AppResult<Json<Value>> {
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

pub(crate) async fn mcp_tools() -> Json<Value> {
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
pub(crate) struct McpCall {
    name: String,
    #[serde(default)]
    arguments: Value,
}

pub(crate) async fn mcp_call(
    State(state): State<AppState>,
    _user: CasesView,
    Json(body): Json<McpCall>,
) -> AppResult<Json<Value>> {
    match body.name.as_str() {
        "list_projects" => Ok(Json(super::projects::projects_list(&state).await?)),
        "list_cases" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            Ok(Json(
                super::cases::cases_list(
                    &state,
                    project_id,
                    super::cases::ListCasesQuery {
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
                super::runs::runs_list(
                    &state,
                    project_id,
                    super::ListQuery {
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
