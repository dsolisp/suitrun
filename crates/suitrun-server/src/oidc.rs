//! OpenID Connect authorization-code login with PKCE.

use axum::{
    extract::{Query, State},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{Duration, Utc};
use openidconnect::{
    core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
    reqwest, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointMaybeSet,
    EndpointNotSet, EndpointSet, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, Scope, TokenResponse,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    auth::{create_session, load_permissions, AuthUser, LoginResponse},
    error::{AppError, AppResult},
    state::AppState,
};

const LOGIN_STATE_TTL_SECS: i64 = 600;
const DEFAULT_OIDC_ROLE_ID: &str = "00000000-0000-4000-8000-000000000003"; // tester

#[derive(Debug, Deserialize)]
pub struct OidcCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

type OidcClient = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

fn http_client() -> AppResult<reqwest::Client> {
    reqwest::ClientBuilder::new()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| AppError::Unavailable(format!("HTTP client: {e}")))
}

async fn build_client(state: &AppState, http: &reqwest::Client) -> AppResult<OidcClient> {
    let issuer = state
        .config
        .oidc_issuer
        .as_deref()
        .ok_or_else(|| AppError::Unavailable("OIDC is not configured".into()))?;
    let client_id = state
        .config
        .oidc_client_id
        .as_deref()
        .ok_or_else(|| AppError::Unavailable("OIDC is not configured".into()))?;
    let redirect = state
        .config
        .oidc_redirect_url()
        .ok_or_else(|| AppError::Unavailable("OIDC requires SUITRUN_PUBLIC_URL".into()))?;

    let metadata = CoreProviderMetadata::discover_async(
        IssuerUrl::new(issuer.to_string()).map_err(|e| AppError::BadRequest(e.to_string()))?,
        http,
    )
    .await
    .map_err(|e| AppError::Unavailable(format!("OIDC discovery failed: {e}")))?;

    let secret = state
        .config
        .oidc_client_secret
        .as_ref()
        .map(|s| ClientSecret::new(s.clone()));

    Ok(
        CoreClient::from_provider_metadata(metadata, ClientId::new(client_id.to_string()), secret)
            .set_redirect_uri(
                RedirectUrl::new(redirect).map_err(|e| AppError::BadRequest(e.to_string()))?,
            ),
    )
}

/// GET /api/v1/auth/oidc/login — redirect browser to the IdP.
#[utoipa::path(
    get,
    path = "/api/v1/auth/oidc/login",
    tag = "auth",
    responses(
        (status = 302, description = "Redirect to IdP"),
        (status = 503, description = "OIDC not configured", body = crate::error::ErrorBody)
    )
)]
pub async fn oidc_login(State(state): State<AppState>) -> AppResult<Response> {
    if !state.config.oidc_enabled() {
        return Err(AppError::Unavailable(
            "OIDC is not configured (set SUITRUN_OIDC_ISSUER, SUITRUN_OIDC_CLIENT_ID, SUITRUN_PUBLIC_URL)"
                .into(),
        ));
    }

    let http = http_client()?;
    let client = build_client(&state, &http).await?;
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
    let (auth_url, csrf, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("openid".into()))
        .add_scope(Scope::new("email".into()))
        .add_scope(Scope::new("profile".into()))
        .set_pkce_challenge(pkce_challenge)
        .url();

    let expires = Utc::now() + Duration::seconds(LOGIN_STATE_TTL_SECS);
    sqlx::query(
        r#"
        INSERT INTO oidc_login_states (state, nonce, pkce_verifier, expires_at)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(csrf.secret())
    .bind(nonce.secret())
    .bind(pkce_verifier.secret())
    .bind(expires)
    .execute(&state.db)
    .await?;

    let _ = sqlx::query("DELETE FROM oidc_login_states WHERE expires_at < now()")
        .execute(&state.db)
        .await;

    Ok(Redirect::temporary(auth_url.as_str()).into_response())
}

/// GET /api/v1/auth/oidc/callback — exchange code, verify ID token, issue session.
#[utoipa::path(
    get,
    path = "/api/v1/auth/oidc/callback",
    tag = "auth",
    params(
        ("code" = Option<String>, Query, description = "Authorization code"),
        ("state" = Option<String>, Query, description = "CSRF state"),
    ),
    responses(
        (status = 302, description = "Redirect to SPA with session fragment"),
        (status = 400, description = "Invalid callback", body = crate::error::ErrorBody)
    )
)]
pub async fn oidc_callback(
    State(state): State<AppState>,
    Query(q): Query<OidcCallbackQuery>,
) -> AppResult<Response> {
    if let Some(err) = q.error.as_deref() {
        let detail = q.error_description.as_deref().unwrap_or(err).to_string();
        return Err(AppError::BadRequest(format!("OIDC error: {detail}")));
    }
    let code = q
        .code
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("missing code".into()))?;
    let state_param = q
        .state
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("missing state".into()))?;

    let pending: Option<(String, String)> = sqlx::query_as(
        r#"
        DELETE FROM oidc_login_states
        WHERE state = $1 AND expires_at > now()
        RETURNING nonce, pkce_verifier
        "#,
    )
    .bind(state_param)
    .fetch_optional(&state.db)
    .await?;

    let Some((nonce_raw, pkce_raw)) = pending else {
        return Err(AppError::BadRequest("invalid or expired OIDC state".into()));
    };

    let http = http_client()?;
    let client = build_client(&state, &http).await?;
    let token_response = client
        .exchange_code(AuthorizationCode::new(code.to_string()))
        .map_err(|e| AppError::BadRequest(format!("token exchange failed: {e}")))?
        .set_pkce_verifier(PkceCodeVerifier::new(pkce_raw))
        .request_async(&http)
        .await
        .map_err(|e| AppError::BadRequest(format!("token exchange failed: {e}")))?;

    let id_token = token_response
        .id_token()
        .ok_or_else(|| AppError::BadRequest("IdP returned no id_token".into()))?;
    let claims = id_token
        .claims(&client.id_token_verifier(), &Nonce::new(nonce_raw))
        .map_err(|e| AppError::BadRequest(format!("id_token verification failed: {e}")))?;

    let issuer = state.config.oidc_issuer.as_deref().unwrap();
    let subject = claims.subject().to_string();
    let email = claims.email().map(|e| e.to_string());
    let email_verified = claims.email_verified().unwrap_or(false);
    let display_name = claims
        .name()
        .and_then(|n| n.get(None))
        .map(|n| n.to_string())
        .or_else(|| email.clone())
        .unwrap_or_else(|| subject.clone());

    let user = find_or_create_oidc_user(
        &state,
        issuer,
        &subject,
        email.as_deref(),
        email_verified,
        &display_name,
    )
    .await?;
    let session = create_session(&state, user).await?;
    let public = state.config.public_url.as_deref().unwrap();
    Ok(Redirect::temporary(&session_redirect_url(public, &session)).into_response())
}

fn session_redirect_url(public_url: &str, session: &LoginResponse) -> String {
    format!(
        "{public_url}/login#token={}&csrf_token={}",
        urlencoding_encode(&session.token),
        urlencoding_encode(&session.csrf_token),
    )
}

fn urlencoding_encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

async fn find_or_create_oidc_user(
    state: &AppState,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
    email_verified: bool,
    display_name: &str,
) -> AppResult<AuthUser> {
    if let Some(user) = load_user_by_oidc(state, issuer, subject).await? {
        return Ok(user);
    }

    if let Some(email) = email {
        if email_verified {
            if let Some(user) = load_user_by_email(state, email).await? {
                link_oidc_identity(state, user.id, issuer, subject).await?;
                return load_user_by_id(state, user.id).await;
            }
            return create_oidc_user(state, issuer, subject, email, display_name).await;
        }
        let exists: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM users WHERE lower(email) = lower($1)")
                .bind(email)
                .fetch_optional(&state.db)
                .await?;
        if exists.is_some() {
            return Err(AppError::BadRequest(
                "email claim is not verified; cannot link existing account".into(),
            ));
        }
        return Err(AppError::BadRequest(
            "verified email claim is required for first OIDC login".into(),
        ));
    }

    Err(AppError::BadRequest(
        "verified email claim is required for first OIDC login".into(),
    ))
}

async fn load_user_by_oidc(
    state: &AppState,
    issuer: &str,
    subject: &str,
) -> AppResult<Option<AuthUser>> {
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name
        FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE u.oidc_issuer = $1 AND u.oidc_subject = $2 AND u.is_active
        "#,
    )
    .bind(issuer)
    .bind(subject)
    .fetch_optional(&state.db)
    .await?;
    match row {
        Some((id, email, display_name, role)) => Ok(Some(AuthUser {
            id,
            email,
            display_name,
            global_role: role,
            permissions: load_permissions(state, id).await?,
            token_scopes: None,
        })),
        None => Ok(None),
    }
}

async fn load_user_by_email(state: &AppState, email: &str) -> AppResult<Option<AuthUser>> {
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name
        FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE lower(u.email) = lower($1) AND u.is_active
        "#,
    )
    .bind(email)
    .fetch_optional(&state.db)
    .await?;
    match row {
        Some((id, email, display_name, role)) => Ok(Some(AuthUser {
            id,
            email,
            display_name,
            global_role: role,
            permissions: load_permissions(state, id).await?,
            token_scopes: None,
        })),
        None => Ok(None),
    }
}

async fn load_user_by_id(state: &AppState, id: Uuid) -> AppResult<AuthUser> {
    let row: (Uuid, String, String, String) = sqlx::query_as(
        r#"
        SELECT u.id, u.email, u.display_name, r.name
        FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE u.id = $1 AND u.is_active
        "#,
    )
    .bind(id)
    .fetch_one(&state.db)
    .await?;
    Ok(AuthUser {
        id: row.0,
        email: row.1,
        display_name: row.2,
        global_role: row.3,
        permissions: load_permissions(state, row.0).await?,
        token_scopes: None,
    })
}

async fn link_oidc_identity(
    state: &AppState,
    user_id: Uuid,
    issuer: &str,
    subject: &str,
) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE users
        SET oidc_issuer = $2, oidc_subject = $3, auth_provider = 'oidc', updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .bind(issuer)
    .bind(subject)
    .execute(&state.db)
    .await?;
    Ok(())
}

async fn create_oidc_user(
    state: &AppState,
    issuer: &str,
    subject: &str,
    email: &str,
    display_name: &str,
) -> AppResult<AuthUser> {
    let role_id = Uuid::parse_str(DEFAULT_OIDC_ROLE_ID).unwrap();
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider, oidc_issuer, oidc_subject)
        VALUES ($1, $2, NULL, $3, 'oidc', $4, $5)
        RETURNING id
        "#,
    )
    .bind(email)
    .bind(display_name)
    .bind(role_id)
    .bind(issuer)
    .bind(subject)
    .fetch_one(&state.db)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(db) if db.constraint().is_some() => {
            AppError::Conflict("user already exists".into())
        }
        other => AppError::from(other),
    })?;
    load_user_by_id(state, id).await
}
