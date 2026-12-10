use std::ops::Deref;

use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
};
use axum::{
    extract::{FromRequestParts, Path, State},
    http::{request::Parts, StatusCode},
    Json,
};
use chrono::{Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    scopes::{normalize_scope, scope_grants, validate_requested_scopes},
    state::AppState,
};

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AuthUser {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub global_role: String,
    pub permissions: Vec<String>,
    /// Present when authenticated via API token; scopes constrain `require`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_scopes: Option<Vec<String>>,
    /// When set, API token may only access this project (#85).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_project_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LoginResponse {
    pub user: AuthUser,
    pub token: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreateApiTokenRequest {
    #[serde(default = "default_token_name")]
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// When set, the token is rejected on other projects' routes.
    #[serde(default)]
    pub project_id: Option<Uuid>,
}

fn default_token_name() -> String {
    "ci".into()
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CreateApiTokenResponse {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    /// Raw secret; shown once. Stored only as SHA-256 hash.
    pub token: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ApiTokenInfo {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub project_id: Option<Uuid>,
    pub created_at: chrono::DateTime<Utc>,
    pub expires_at: Option<chrono::DateTime<Utc>>,
    pub revoked_at: Option<chrono::DateTime<Utc>>,
}

pub fn hash_password(password: &str) -> AppResult<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!(e)))?
        .to_string();
    Ok(hash)
}

pub fn verify_password(password: &str, hash: &str) -> AppResult<bool> {
    let parsed = PasswordHash::new(hash).map_err(|e| AppError::Anyhow(anyhow::anyhow!(e)))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

pub fn hash_token(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub(crate) async fn load_permissions(state: &AppState, user_id: Uuid) -> AppResult<Vec<String>> {
    let permissions: Vec<(String,)> = sqlx::query_as(
        "SELECT permission FROM role_permissions WHERE role_id = (SELECT global_role_id FROM users WHERE id = $1)",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    Ok(permissions.into_iter().map(|(p,)| p).collect())
}

pub async fn bootstrap_admin(state: &AppState) -> AppResult<()> {
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM users LIMIT 1")
        .fetch_optional(&state.db)
        .await?;
    if exists.is_some() {
        return Ok(());
    }

    let password_hash = hash_password(&state.config.bootstrap_admin_password)?;
    sqlx::query(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES (lower($1), 'Admin', $2, '00000000-0000-4000-8000-000000000001', 'local')
        "#,
    )
    .bind(&state.config.bootstrap_admin_email)
    .bind(password_hash)
    .execute(&state.db)
    .await?;

    tracing::info!(
        email = %state.config.bootstrap_admin_email,
        "bootstrapped local admin user"
    );
    Ok(())
}

pub async fn login(state: &AppState, req: LoginRequest) -> AppResult<LoginResponse> {
    let row: Option<(Uuid, String, String, Option<String>, String)> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, u.password_hash, r.name
        FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE lower(u.email) = lower($1) AND u.is_active
        "#,
    )
    .bind(&req.email)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, email, display_name, password_hash, role)) = row else {
        return Err(AppError::Unauthorized);
    };
    let Some(password_hash) = password_hash else {
        return Err(AppError::Unauthorized);
    };
    if !verify_password(&req.password, &password_hash)? {
        return Err(AppError::Unauthorized);
    }

    let permissions = load_permissions(state, id).await?;
    create_session(
        state,
        AuthUser {
            id,
            email,
            display_name,
            global_role: role,
            permissions,
            token_scopes: None,
            token_project_id: None,
        },
    )
    .await
}

/// Issue a normal browser session (shared by password and OIDC login).
pub async fn create_session(state: &AppState, user: AuthUser) -> AppResult<LoginResponse> {
    let raw = random_token();
    let token_hash = hash_token(&raw);
    let expires = Utc::now() + Duration::days(14);

    sqlx::query(
        r#"
        INSERT INTO sessions (user_id, token_hash, expires_at)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(user.id)
    .bind(&token_hash)
    .bind(expires)
    .execute(&state.db)
    .await?;

    Ok(LoginResponse { user, token: raw })
}

pub async fn user_from_bearer(state: &AppState, bearer: &str) -> AppResult<AuthUser> {
    let token_hash = hash_token(bearer);
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name
        FROM sessions s
        JOIN users u ON u.id = s.user_id
        JOIN roles r ON r.id = u.global_role_id
        WHERE s.token_hash = $1 AND s.expires_at > now() AND u.is_active
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await?;

    if let Some((id, email, display_name, role)) = row {
        let permissions = load_permissions(state, id).await?;
        return Ok(AuthUser {
            id,
            email,
            display_name,
            global_role: role,
            permissions,
            token_scopes: None,
            token_project_id: None,
        });
    }

    // API token path (include scopes + optional project bind)
    #[derive(sqlx::FromRow)]
    struct TokenAuthRow {
        id: Uuid,
        email: String,
        display_name: String,
        role: String,
        scopes: Vec<String>,
        project_id: Option<Uuid>,
    }
    let row: Option<TokenAuthRow> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name AS role, t.scopes, t.project_id
        FROM api_tokens t
        JOIN users u ON u.id = t.user_id
        JOIN roles r ON r.id = u.global_role_id
        WHERE t.token_hash = $1
          AND t.revoked_at IS NULL
          AND (t.expires_at IS NULL OR t.expires_at > now())
          AND u.is_active
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await?;

    let Some(row) = row else {
        return Err(AppError::Unauthorized);
    };
    let TokenAuthRow {
        id,
        email,
        display_name,
        role,
        scopes,
        project_id,
    } = row;
    let permissions = load_permissions(state, id).await?;
    let scopes: Vec<String> = scopes.into_iter().map(|s| normalize_scope(&s)).collect();

    Ok(AuthUser {
        id,
        email,
        display_name,
        global_role: role,
        permissions,
        token_scopes: Some(scopes),
        token_project_id: project_id,
    })
}

impl AuthUser {
    pub fn require(&self, permission: &str) -> AppResult<()> {
        let role_ok = self
            .permissions
            .iter()
            .any(|p| p == permission || p == "admin");
        if !role_ok {
            return Err(AppError::Forbidden);
        }
        if let Some(scopes) = &self.token_scopes {
            let scope_ok = scopes.iter().any(|s| scope_grants(s, permission));
            if !scope_ok {
                return Err(AppError::Forbidden);
            }
        }
        Ok(())
    }

    /// Project-bound API tokens may not touch another project (#85).
    pub fn require_project(&self, project_id: Uuid) -> AppResult<()> {
        match self.token_project_id {
            Some(bound) if bound != project_id => Err(AppError::Forbidden),
            _ => Ok(()),
        }
    }

    /// Bound API tokens cannot perform global admin / mint / create-project actions.
    pub fn require_unbound(&self) -> AppResult<()> {
        if self.token_project_id.is_some() {
            Err(AppError::Forbidden)
        } else {
            Ok(())
        }
    }

    /// Resolve owning project for `id` and enforce the token binding. Returns the project id.
    pub(crate) async fn require_owned<'e, E>(
        &self,
        ex: E,
        kind: crate::api::Owned,
        id: Uuid,
    ) -> AppResult<Uuid>
    where
        E: sqlx::Executor<'e, Database = sqlx::Postgres>,
    {
        let project_id = crate::api::project_of(ex, kind, id).await?;
        self.require_project(project_id)?;
        Ok(project_id)
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(AppError::Unauthorized)?;
        let bearer = auth.strip_prefix("Bearer ").ok_or(AppError::Unauthorized)?;
        user_from_bearer(state, bearer).await
    }
}

#[utoipa::path(post, path = "/api/v1/auth/tokens", tag = "auth", security(("bearer" = [])), request_body = CreateApiTokenRequest,
    responses( (status = 201, description = "Token created (secret shown once)", body = CreateApiTokenResponse), (status = 400, description = "Bad request", body = crate::error::ErrorBody), (status = 403, description = "Forbidden", body = crate::error::ErrorBody) ))]
pub async fn create_api_token(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<CreateApiTokenRequest>,
) -> AppResult<(StatusCode, Json<CreateApiTokenResponse>)> {
    // Session auth (no token_scopes) or admin-scoped token can mint tokens.
    if user.token_scopes.is_some() {
        user.require("admin")?;
    }
    // Bound tokens may only mint another token for the same project.
    if let Some(bound) = user.token_project_id {
        match body.project_id {
            Some(pid) if pid == bound => {}
            _ => return Err(AppError::Forbidden),
        }
    }

    let requested = if body.scopes.is_empty() {
        vec!["results.write".into(), "runs.write".into()]
    } else {
        body.scopes.clone()
    };
    let scopes =
        validate_requested_scopes(&requested, &user.permissions).map_err(AppError::BadRequest)?;

    if let Some(pid) = body.project_id {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1)")
                .bind(pid)
                .fetch_one(&state.db)
                .await?;
        if !exists {
            return Err(AppError::BadRequest("project_id not found".into()));
        }
    }

    let raw = random_token();
    let token_hash = hash_token(&raw);
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO api_tokens (user_id, name, token_hash, scopes, project_id)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id
        "#,
    )
    .bind(user.id)
    .bind(&body.name)
    .bind(&token_hash)
    .bind(&scopes)
    .bind(body.project_id)
    .fetch_one(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateApiTokenResponse {
            id,
            name: body.name,
            scopes,
            project_id: body.project_id,
            token: raw,
        }),
    ))
}

#[utoipa::path(get, path = "/api/v1/auth/tokens", tag = "auth", security(("bearer" = [])), params(crate::api::ListQuery),
    responses((status = 200, description = "Own tokens", body = crate::api::Page<ApiTokenInfo>)))]
pub async fn list_api_tokens(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Query(q): axum::extract::Query<crate::api::ListQuery>,
) -> AppResult<Json<crate::api::Page<ApiTokenInfo>>> {
    Ok(Json(
        crate::api::list_scoped_page(
            &state.db,
            r#"
            SELECT id, name, scopes, project_id, created_at, expires_at, revoked_at
            FROM api_tokens
            WHERE user_id = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
            "SELECT count(*) FROM api_tokens WHERE user_id = $1",
            user.id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/auth/tokens/{id}", tag = "auth", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Token id")),
    responses( (status = 204, description = "Revoked"), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub async fn revoke_api_token(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let n = sqlx::query(
        r#"
        UPDATE api_tokens
        SET revoked_at = now()
        WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
        "#,
    )
    .bind(id)
    .bind(user.id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

macro_rules! perm {
    ($ty:ident, $name:expr) => {
        #[derive(Clone)]
        pub struct $ty(pub AuthUser);
        impl Deref for $ty {
            type Target = AuthUser;
            fn deref(&self) -> &AuthUser {
                &self.0
            }
        }
        impl FromRequestParts<AppState> for $ty {
            type Rejection = AppError;
            async fn from_request_parts(
                parts: &mut Parts,
                state: &AppState,
            ) -> Result<Self, Self::Rejection> {
                let user = AuthUser::from_request_parts(parts, state).await?;
                user.require($name)?;
                Ok(Self(user))
            }
        }
    };
}
perm!(CasesView, "cases.view");
perm!(CasesEdit, "cases.edit");
perm!(ProjectManage, "project.manage");
perm!(RunsManage, "runs.manage");
perm!(ResultsEdit, "results.edit");
perm!(RequirementsManage, "requirements.manage");
perm!(IntegrationsManage, "integrations.manage");
perm!(ReportsView, "reports.view");
perm!(UsersManage, "users.manage");
