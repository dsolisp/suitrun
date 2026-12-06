use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, UsersManage};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::cases::{insert_case, CaseCreated, CaseStepInput, CreateCase};
use crate::imports::{parse_testlink_xml, parse_testrail_csv};

#[derive(Debug, Deserialize)]
pub(crate) struct ImportBody {
    project_id: Uuid,
    folder_id: Option<Uuid>,
    content: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum ImportCaseItem {
    Ok(super::cases::CaseCreated),
    Err { error: String, title: String },
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ImportResult {
    pub created: usize,
    pub cases: Vec<ImportCaseItem>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct AdminUser {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct OidcStatus {
    pub enabled: bool,
    pub issuer: Option<String>,
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SamlDocs {
    pub status: String,
    pub docs: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AiDraftStep {
    pub action: String,
    pub expected: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AiDraftCase {
    pub title: String,
    pub summary: String,
    pub preconditions: String,
    pub steps: Vec<AiDraftStep>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct McpToolInputSchema {
    #[serde(rename = "type")]
    pub schema_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: McpToolInputSchema,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct McpToolsCatalog {
    pub tools: Vec<McpTool>,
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
) -> AppResult<Json<ImportResult>> {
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
                imported.push(ImportCaseItem::Ok(v));
            }
            Err(e) => {
                imported.push(ImportCaseItem::Err {
                    error: e.to_string(),
                    title: c.title,
                });
            }
        }
    }
    Ok(Json(ImportResult {
        created,
        cases: imported,
    }))
}

pub(crate) async fn import_testlink_xml(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<ImportResult>> {
    let cases = parse_testlink_xml(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

pub(crate) async fn import_testrail_csv(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<ImportResult>> {
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

pub(crate) async fn list_users(
    State(state): State<AppState>,
    _user: UsersManage,
) -> AppResult<Json<Vec<AdminUser>>> {
    let rows = sqlx::query_as::<_, AdminUser>(
        r#"
        SELECT u.id, u.email, u.display_name, r.name AS role, u.is_active, u.created_at
        FROM users u JOIN roles r ON r.id = u.global_role_id
        ORDER BY u.email
        "#,
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

pub(crate) async fn oidc_status(State(state): State<AppState>) -> Json<OidcStatus> {
    let enabled = state.config.oidc_issuer.is_some() && state.config.oidc_client_id.is_some();
    Json(OidcStatus {
        enabled,
        issuer: state.config.oidc_issuer.clone(),
        client_id: state.config.oidc_client_id.clone(),
    })
}

pub(crate) async fn saml_docs() -> Json<SamlDocs> {
    Json(SamlDocs {
        status: "planned".into(),
        docs: "https://docs.suitrun.dev/integrations/saml".into(),
        message: "SAML SSO is documented; enable via enterprise config when available.".into(),
    })
}

#[derive(Debug, Deserialize)]
pub(crate) struct AiDraftRequest {
    title: String,
    #[serde(default)]
    context: String,
}

pub(crate) async fn ai_draft_case(
    _user: CasesEdit,
    Json(body): Json<AiDraftRequest>,
) -> AppResult<Json<AiDraftCase>> {
    let steps = vec![
        AiDraftStep {
            action: format!("Prepare environment for: {}", body.title),
            expected: "Environment is ready".into(),
        },
        AiDraftStep {
            action: format!("Execute primary flow for: {}", body.title),
            expected: "Flow completes without errors".into(),
        },
        AiDraftStep {
            action: "Verify side effects and cleanup".into(),
            expected: "System state matches expectations".into(),
        },
    ];
    Ok(Json(AiDraftCase {
        title: body.title.clone(),
        summary: format!("Draft generated for '{}'. {}", body.title, body.context),
        preconditions: "User is authenticated with appropriate permissions.".into(),
        steps,
        source: "stub".into(),
    }))
}

pub(crate) async fn mcp_tools() -> Json<McpToolsCatalog> {
    Json(McpToolsCatalog {
        tools: vec![
            McpTool {
                name: "list_projects".into(),
                description: "List Suitrun projects".into(),
                input_schema: McpToolInputSchema {
                    schema_type: "object".into(),
                    properties: Some(json!({})),
                    required: None,
                },
            },
            McpTool {
                name: "list_cases".into(),
                description: "List cases in a project".into(),
                input_schema: McpToolInputSchema {
                    schema_type: "object".into(),
                    properties: Some(json!({
                        "project_id": { "type": "string", "format": "uuid" }
                    })),
                    required: Some(vec!["project_id".into()]),
                },
            },
            McpTool {
                name: "list_runs".into(),
                description: "List runs in a project".into(),
                input_schema: McpToolInputSchema {
                    schema_type: "object".into(),
                    properties: Some(json!({
                        "project_id": { "type": "string", "format": "uuid" }
                    })),
                    required: Some(vec!["project_id".into()]),
                },
            },
        ],
    })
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
        "list_projects" => {
            let list = super::projects::projects_list(&state).await?;
            Ok(Json(serde_json::to_value(list).map_err(anyhow::Error::from)?))
        }
        "list_cases" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            let list = super::cases::cases_list(
                &state,
                project_id,
                super::cases::ListCasesQuery {
                    folder_id: None,
                    limit: Some(50),
                    offset: Some(0),
                },
            )
            .await?;
            Ok(Json(serde_json::to_value(list).map_err(anyhow::Error::from)?))
        }
        "list_runs" => {
            let project_id = body
                .arguments
                .get("project_id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
            let list = super::runs::runs_list(
                &state,
                project_id,
                super::ListQuery {
                    limit: 50,
                    offset: 0,
                },
            )
            .await?;
            Ok(Json(serde_json::to_value(list).map_err(anyhow::Error::from)?))
        }
        other => Err(AppError::BadRequest(format!("unknown tool: {other}"))),
    }
}
