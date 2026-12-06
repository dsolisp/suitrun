use super::prelude::*;
use crate::auth::{CasesEdit, UsersManage};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::cases::CaseCreated;
use crate::imports::{parse_testlink_xml, parse_testrail_csv};

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct ImportBody {
    pub project_id: Uuid,
    pub folder_id: Option<Uuid>,
    pub content: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ImportResult {
    pub created: usize,
    pub cases: Vec<CaseCreated>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct AdminUser {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

pub(crate) async fn ensure_import_folder(
    state: &AppState,
    project_id: Uuid,
    folder_id: Option<Uuid>,
) -> AppResult<Uuid> {
    if let Some(fid) = folder_id {
        return Ok(fid);
    }
    sqlx::query_scalar(
        r#"SELECT id FROM folders WHERE project_id = $1 AND parent_id IS NULL ORDER BY position LIMIT 1"#,
    )
    .bind(project_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::BadRequest("no root folder; create a project first".into()))
}

pub(crate) async fn import_cases_into_project(
    state: &AppState,
    user: &AuthUser,
    project_id: Uuid,
    folder_id: Uuid,
    cases: Vec<crate::imports::ImportedCase>,
) -> AppResult<Json<ImportResult>> {
    if cases.is_empty() {
        return Ok(Json(ImportResult {
            created: 0,
            cases: Vec::new(),
        }));
    }

    let n =
        i64::try_from(cases.len()).map_err(|_| AppError::BadRequest("too many cases".into()))?;
    let mut tx = state.db.begin().await?;
    let project_key: String =
        sqlx::query_scalar("SELECT key FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
    let end_counter: i64 = sqlx::query_scalar(
        r#"UPDATE projects SET case_counter = case_counter + $2, updated_at = now() WHERE id = $1 RETURNING case_counter"#,
    )
    .bind(project_id)
    .bind(n)
    .fetch_one(&mut *tx)
    .await?;
    let start = end_counter - n + 1;

    let case_ids: Vec<Uuid> = (0..cases.len()).map(|_| Uuid::new_v4()).collect();
    let version_ids: Vec<Uuid> = (0..cases.len()).map(|_| Uuid::new_v4()).collect();
    let external_keys: Vec<String> = (0..cases.len())
        .map(|i| format!("{project_key}-{}", start + i as i64))
        .collect();
    let titles: Vec<&str> = cases.iter().map(|c| c.title.as_str()).collect();
    let summaries: Vec<&str> = cases.iter().map(|c| c.summary.as_str()).collect();
    let preconditions: Vec<&str> = cases.iter().map(|c| c.preconditions.as_str()).collect();

    sqlx::query(
        r#"
        INSERT INTO cases (
            id, project_id, folder_id, external_key, title, priority, case_type, tags, created_by
        )
        SELECT u.id, $1, $2, u.external_key, u.title, 'medium', 'functional', ARRAY['imported']::text[], $3
        FROM UNNEST($4::uuid[], $5::text[], $6::text[]) AS u(id, external_key, title)
        "#,
    )
    .bind(project_id)
    .bind(folder_id)
    .bind(user.id)
    .bind(&case_ids)
    .bind(&external_keys)
    .bind(&titles)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO case_versions (id, case_id, version, summary, preconditions, created_by)
        SELECT u.id, u.case_id, 1, u.summary, u.preconditions, $1
        FROM UNNEST($2::uuid[], $3::uuid[], $4::text[], $5::text[])
          AS u(id, case_id, summary, preconditions)
        "#,
    )
    .bind(user.id)
    .bind(&version_ids)
    .bind(&case_ids)
    .bind(&summaries)
    .bind(&preconditions)
    .execute(&mut *tx)
    .await?;

    let mut step_version_ids = Vec::new();
    let mut step_positions = Vec::new();
    let mut step_actions = Vec::new();
    let mut step_expecteds = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        for (pos, (action, expected)) in c.steps.iter().enumerate() {
            step_version_ids.push(version_ids[i]);
            step_positions.push(pos as i32);
            step_actions.push(action.as_str());
            step_expecteds.push(expected.as_str());
        }
    }
    if !step_version_ids.is_empty() {
        sqlx::query(
            r#"
            INSERT INTO case_steps (case_version_id, position, action, expected)
            SELECT u.case_version_id, u.position, u.action, u.expected
            FROM UNNEST($1::uuid[], $2::int[], $3::text[], $4::text[])
              AS u(case_version_id, position, action, expected)
            "#,
        )
        .bind(&step_version_ids)
        .bind(&step_positions)
        .bind(&step_actions)
        .bind(&step_expecteds)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    let imported = case_ids
        .iter()
        .zip(external_keys.iter())
        .zip(titles.iter())
        .map(|((id, external_key), title)| CaseCreated {
            id: *id,
            external_key: external_key.clone(),
            title: (*title).to_string(),
            project_id,
            current_version: 1,
        })
        .collect();

    Ok(Json(ImportResult {
        created: cases.len(),
        cases: imported,
    }))
}

#[utoipa::path(post, path = "/api/v1/imports/testlink-xml", tag = "imports", security(("bearer" = [])), request_body = ImportBody,
    responses((status = 200, description = "Import result", body = ImportResult)))]
pub(crate) async fn import_testlink_xml(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<ImportResult>> {
    let cases = parse_testlink_xml(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

#[utoipa::path(post, path = "/api/v1/imports/testrail-csv", tag = "imports", security(("bearer" = [])), request_body = ImportBody,
    responses((status = 200, description = "Import result", body = ImportResult)))]
pub(crate) async fn import_testrail_csv(
    State(state): State<AppState>,
    user: CasesEdit,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<ImportResult>> {
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

#[utoipa::path(get, path = "/api/v1/admin/users", tag = "admin", security(("bearer" = [])), params(ListQuery),
    responses((status = 200, description = "Users", body = Page<AdminUser>)))]
pub(crate) async fn list_users(
    State(state): State<AppState>,
    _user: UsersManage,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<AdminUser>>> {
    Ok(Json(
        list_page(
            &state.db,
            r#"SELECT u.id, u.email, u.display_name, r.name AS role, u.is_active, u.created_at FROM users u JOIN roles r ON r.id = u.global_role_id ORDER BY u.email LIMIT $1 OFFSET $2"#,
            "SELECT count(*) FROM users",
            q,
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/integrations/oidc", tag = "integrations", responses((status = 200, description = "OIDC status JSON")))]
pub(crate) async fn oidc_status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "enabled": state.config.oidc_issuer.is_some() && state.config.oidc_client_id.is_some(),
        "issuer": state.config.oidc_issuer,
        "client_id": state.config.oidc_client_id,
    }))
}

#[utoipa::path(get, path = "/api/v1/docs/saml", tag = "integrations", responses((status = 200, description = "SAML docs stub JSON")))]
pub(crate) async fn saml_docs() -> Json<Value> {
    Json(json!({
        "status": "planned",
        "docs": "https://docs.suitrun.dev/integrations/saml",
        "message": "SAML SSO is documented; enable via enterprise config when available."
    }))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct AiDraftSimilarCase {
    pub title: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct AiDraftRequest {
    pub title: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub requirement_id: Option<Uuid>,
    #[serde(default)]
    pub similar_cases: Vec<AiDraftSimilarCase>,
}

#[utoipa::path(
    post,
    path = "/api/v1/ai/draft-case",
    tag = "ai",
    security(("bearer" = [])),
    request_body = AiDraftRequest,
    responses(
        (status = 200, description = "Model-generated draft case", body = crate::labeling::DraftCase),
        (status = 404, description = "Requirement not found", body = crate::error::ErrorBody),
        (status = 503, description = "AI adapter not configured or model call failed", body = crate::error::ErrorBody),
    )
)]
pub(crate) async fn ai_draft_case(
    State(state): State<AppState>,
    _user: CasesEdit,
    Json(body): Json<AiDraftRequest>,
) -> AppResult<Json<crate::labeling::DraftCase>> {
    let requirement = if let Some(id) = body.requirement_id {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT title, description FROM requirements WHERE id = $1")
                .bind(id)
                .fetch_optional(&state.db)
                .await?;
        let Some((title, description)) = row else {
            return Err(AppError::NotFound);
        };
        Some(if description.trim().is_empty() {
            title
        } else {
            format!("{title}\n{description}")
        })
    } else {
        None
    };
    let similar: Vec<(String, String)> = body
        .similar_cases
        .into_iter()
        .map(|c| (c.title, c.summary))
        .collect();
    let draft = crate::labeling::draft_case(
        &state.http,
        &state.config.ai,
        &body.title,
        &body.context,
        requirement.as_deref(),
        &similar,
    )
    .await?;
    Ok(Json(draft))
}
