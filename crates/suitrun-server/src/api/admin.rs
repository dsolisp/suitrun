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

/// System roles assignable via admin PATCH (OpenAPI enum → web schema).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum GlobalRole {
    Admin,
    Lead,
    Tester,
    Viewer,
}

impl GlobalRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Lead => "lead",
            Self::Tester => "tester",
            Self::Viewer => "viewer",
        }
    }
}

pub(crate) async fn ensure_import_folder(
    state: &AppState,
    project_id: Uuid,
    folder_id: Option<Uuid>,
) -> AppResult<Uuid> {
    if let Some(fid) = folder_id {
        ensure_in_project(&state.db, Owned::Folder, fid, project_id).await?;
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
    user.require_project(body.project_id)?;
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
    user.require_project(body.project_id)?;
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

#[utoipa::path(get, path = "/api/v1/admin/users", tag = "admin", security(("bearer" = [])), params(ListQuery),
    responses((status = 200, description = "Users", body = Page<AdminUser>)))]
pub(crate) async fn list_users(
    State(state): State<AppState>,
    user: UsersManage,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<AdminUser>>> {
    user.require_unbound()?;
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

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PatchUser {
    #[serde(default)]
    pub role: Option<GlobalRole>,
    #[serde(default)]
    pub is_active: Option<bool>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/admin/users/{id}",
    tag = "admin",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    request_body = PatchUser,
    responses(
        (status = 200, description = "Updated user", body = AdminUser),
        (status = 400, description = "Bad request", body = crate::error::ErrorBody),
        (status = 403, description = "Forbidden", body = crate::error::ErrorBody),
        (status = 404, description = "Not found", body = crate::error::ErrorBody),
    )
)]
pub(crate) async fn patch_user(
    State(state): State<AppState>,
    actor: UsersManage,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchUser>,
) -> AppResult<Json<AdminUser>> {
    actor.require_unbound()?;
    if body.role.is_none() && body.is_active.is_none() {
        return Err(AppError::BadRequest("provide role and/or is_active".into()));
    }
    if body.is_active == Some(false) && id == actor.id {
        return Err(AppError::BadRequest(
            "cannot deactivate your own account".into(),
        ));
    }

    let role_id: Option<Uuid> = if let Some(role) = body.role {
        let rid: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM roles WHERE name = $1 AND is_system")
                .bind(role.as_str())
                .fetch_optional(&state.db)
                .await?;
        Some(rid.ok_or_else(|| AppError::BadRequest(format!("unknown role '{}'", role.as_str())))?)
    } else {
        None
    };

    let demote = body.role.is_some_and(|r| r != GlobalRole::Admin);
    let deactivate = body.is_active == Some(false);
    let mut tx = state.db.begin().await?;

    // Lock active admins so concurrent demotions cannot wipe the last admin.
    let active_admins: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT u.id FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE r.name = 'admin' AND u.is_active
        ORDER BY u.id
        FOR UPDATE OF u
        "#,
    )
    .fetch_all(&mut *tx)
    .await?;

    let target_is_admin = active_admins.contains(&id);
    if target_is_admin && (demote || deactivate) {
        let remaining = active_admins.iter().filter(|uid| **uid != id).count();
        if remaining == 0 {
            return Err(AppError::BadRequest(
                "cannot remove the last active admin".into(),
            ));
        }
    }

    let n = sqlx::query(
        r#"
        UPDATE users SET
            global_role_id = COALESCE($2, global_role_id),
            is_active = COALESCE($3, is_active),
            updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(role_id)
    .bind(body.is_active)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;

    Ok(Json(
        fetch_one(
            &state.db,
            r#"SELECT u.id, u.email, u.display_name, r.name AS role, u.is_active, u.created_at
               FROM users u JOIN roles r ON r.id = u.global_role_id WHERE u.id = $1"#,
            id,
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/integrations/oidc", tag = "integrations", responses((status = 200, description = "OIDC status JSON")))]
pub(crate) async fn oidc_status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "enabled": state.config.oidc_enabled(),
        "issuer": state.config.oidc_issuer,
        "client_id": state.config.oidc_client_id,
        "login_path": "/api/v1/auth/oidc/login",
    }))
}

/// Whether one-click GitHub issues are available (token present). Never returns the token.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GithubStatus {
    pub enabled: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/integrations/github",
    tag = "integrations",
    security(("bearer" = [])),
    responses((status = 200, description = "GitHub integration status", body = GithubStatus))
)]
pub(crate) async fn github_status(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Json<GithubStatus> {
    Json(GithubStatus {
        enabled: state.config.github_issues_enabled(),
    })
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct AiDraftRequest {
    pub title: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub requirement_id: Option<Uuid>,
    #[serde(default)]
    pub similar_cases: Vec<crate::labeling::AiDraftSimilarCase>,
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
    user: CasesEdit,
    Json(body): Json<AiDraftRequest>,
) -> AppResult<Json<crate::labeling::DraftCase>> {
    if !state.config.ai.enabled {
        return Err(AppError::Unavailable(
            "AI adapter is not configured; set SUITRUN_AI_ENABLED=true".into(),
        ));
    }
    if let Some(id) = body.requirement_id {
        user.require_owned(&state.db, Owned::Requirement, id)
            .await?;
    }
    let requirement = match body.requirement_id {
        Some(id) => {
            let r = super::plans::load_requirement(&state, id).await?;
            Some(if r.description.trim().is_empty() {
                r.title
            } else {
                format!("{}\n{}", r.title, r.description)
            })
        }
        None => None,
    };
    let draft = crate::labeling::draft_case(
        &state.http,
        &state.config.ai,
        &body.title,
        &body.context,
        requirement.as_deref(),
        &body.similar_cases,
    )
    .await?;
    Ok(Json(draft))
}
