//! OIDC login against an in-process mock IdP (discovery + authorize + token + JWKS).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use http_body_util::BodyExt;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use suitrun::api;
use suitrun::auth;
use suitrun::config::Config;
use suitrun::state::AppState;
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Clone)]
struct IdpState {
    issuer: String,
    private_pem: String,
    public_n: String,
    public_e: String,
    /// code → (nonce, mode)
    codes: Arc<Mutex<HashMap<String, (String, TokenMode)>>>,
}

#[derive(Clone, Copy)]
enum TokenMode {
    Good,
    Tampered,
    Expired,
    WrongNonce,
    /// Custom email / verified / subject for allowlist callback tests.
    Profile {
        email: &'static str,
        email_verified: bool,
        sub: &'static str,
    },
}

#[derive(Deserialize)]
struct AuthorizeQuery {
    redirect_uri: String,
    state: String,
    nonce: Option<String>,
}

#[derive(Deserialize)]
struct TokenForm {
    code: String,
}

#[derive(Clone, Serialize)]
struct IdClaims {
    iss: String,
    sub: String,
    aud: String,
    exp: u64,
    iat: u64,
    nonce: String,
    email: String,
    email_verified: bool,
    name: String,
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn mint_keypair() -> (String, String, String) {
    let mut rng = rand::thread_rng();
    let private = RsaPrivateKey::new(&mut rng, 2048).unwrap();
    let public = RsaPublicKey::from(&private);
    let private_pem = private
        .to_pkcs1_pem(rsa::pkcs1::LineEnding::LF)
        .unwrap()
        .to_string();
    let n = b64url(&public.n().to_bytes_be());
    let e = b64url(&public.e().to_bytes_be());
    (private_pem, n, e)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn sign_id_token(state: &IdpState, claims: &IdClaims, tamper: bool) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key".into());
    let key = EncodingKey::from_rsa_pem(state.private_pem.as_bytes()).unwrap();
    let token = encode(&header, claims, &key).unwrap();
    if !tamper {
        return token;
    }
    // Keep header + signature; swap in a well-formed payload with a forged claim.
    // Decode fails only at JWKS signature verification, not at base64/JWT parse.
    let (head, rest) = token.split_once('.').expect("jwt header");
    let (_, sig) = rest.split_once('.').expect("jwt payload");
    let mut forged = claims.clone();
    forged.sub = "forged-subject".into();
    let forged_payload = b64url(serde_json::to_vec(&forged).expect("claims json").as_slice());
    format!("{head}.{forged_payload}.{sig}")
}

async fn discovery(State(s): State<IdpState>) -> Json<Value> {
    Json(json!({
        "issuer": s.issuer,
        "authorization_endpoint": format!("{}/authorize", s.issuer),
        "token_endpoint": format!("{}/token", s.issuer),
        "jwks_uri": format!("{}/jwks", s.issuer),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": ["openid", "email", "profile"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post"],
        "claims_supported": ["sub", "email", "email_verified", "name", "iss", "aud", "exp", "iat", "nonce"],
    }))
}

async fn jwks(State(s): State<IdpState>) -> Json<Value> {
    Json(json!({
        "keys": [{
            "kty": "RSA",
            "kid": "test-key",
            "use": "sig",
            "alg": "RS256",
            "n": s.public_n,
            "e": s.public_e,
        }]
    }))
}

async fn authorize(State(s): State<IdpState>, Query(q): Query<AuthorizeQuery>) -> Response {
    let nonce = q.nonce.unwrap_or_else(|| "missing-nonce".into());
    let code = Uuid::new_v4().to_string();
    s.codes
        .lock()
        .unwrap()
        .insert(code.clone(), (nonce, TokenMode::Good));
    let loc = format!(
        "{}?code={}&state={}",
        q.redirect_uri,
        urlencoding(&code),
        urlencoding(&q.state)
    );
    Redirect::temporary(&loc).into_response()
}

async fn token(State(s): State<IdpState>, Form(form): Form<TokenForm>) -> Response {
    let Some((nonce, mode)) = s.codes.lock().unwrap().remove(&form.code) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    };
    let (exp, nonce, tamper, email, email_verified, sub) = match mode {
        TokenMode::Good => (
            now() + 3600,
            nonce,
            false,
            "sso@example.com",
            true,
            "oidc-user-1",
        ),
        TokenMode::Expired => (
            now() - 60,
            nonce,
            false,
            "sso@example.com",
            true,
            "oidc-user-1",
        ),
        TokenMode::WrongNonce => (
            now() + 3600,
            "not-the-nonce".into(),
            false,
            "sso@example.com",
            true,
            "oidc-user-1",
        ),
        TokenMode::Tampered => (
            now() + 3600,
            nonce,
            true,
            "sso@example.com",
            true,
            "oidc-user-1",
        ),
        TokenMode::Profile {
            email,
            email_verified,
            sub,
        } => (now() + 3600, nonce, false, email, email_verified, sub),
    };
    let claims = IdClaims {
        iss: s.issuer.clone(),
        sub: sub.into(),
        aud: "suitrun-ci".into(),
        exp,
        iat: now(),
        nonce,
        email: email.into(),
        email_verified,
        name: "SSO User".into(),
    };
    let id_token = sign_id_token(&s, &claims, tamper);
    Json(json!({
        "access_token": "access",
        "token_type": "Bearer",
        "expires_in": 3600,
        "id_token": id_token,
    }))
    .into_response()
}

fn urlencoding(v: &str) -> String {
    url::form_urlencoded::byte_serialize(v.as_bytes()).collect()
}

async fn start_idp() -> (String, IdpState, tokio::task::JoinHandle<()>) {
    let (private_pem, public_n, public_e) = mint_keypair();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let issuer = format!("http://{addr}");
    let state = IdpState {
        issuer: issuer.clone(),
        private_pem,
        public_n,
        public_e,
        codes: Arc::new(Mutex::new(HashMap::new())),
    };
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .with_state(state.clone());
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    (issuer, state, handle)
}

fn suitrun_config(issuer: &str, public_url: &str, attach: std::path::PathBuf) -> Config {
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        attachment_dir: attach,
        web_dist: None,
        public_url: Some(public_url.to_string()),
        oidc_issuer: Some(issuer.to_string()),
        oidc_client_id: Some("suitrun-ci".into()),
        oidc_client_secret: None,
        oidc_allowed_domains: vec![],
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        github_token: None,
        github_api_base: "https://api.github.com".into(),
        ai: Default::default(),
    }
}

async fn json(app: &Router, req: Request<Body>) -> (StatusCode, Option<String>, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, loc, body)
}

fn parse_query(url: &str) -> HashMap<String, String> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    url::form_urlencoded::parse(q.as_bytes())
        .into_owned()
        .collect()
}

async fn boot_with_domains(
    pool: sqlx::PgPool,
    issuer: &str,
    domains: Vec<String>,
) -> (Router, AppState) {
    let dir = std::env::temp_dir().join(format!("suitrun-oidc-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = suitrun_config(issuer, "http://suitrun.test", dir);
    cfg.oidc_allowed_domains = domains;
    let state = AppState::new(pool, cfg);
    auth::bootstrap_admin(&state).await.unwrap();
    let app = Router::new().nest("/api/v1", api::router(state.clone()));
    (app, state)
}

async fn boot(pool: sqlx::PgPool, issuer: &str) -> Router {
    boot_with_domains(pool, issuer, vec![]).await.0
}

#[sqlx::test(migrations = "./migrations")]
async fn oidc_happy_path(pool: sqlx::PgPool) {
    let (issuer, _idp, _h) = start_idp().await;
    let app = boot(pool, &issuer).await;

    let status = json(
        &app,
        Request::builder()
            .uri("/api/v1/integrations/oidc")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status.0, StatusCode::OK);
    assert_eq!(status.2["enabled"], true);

    let (st, loc, _) = json(
        &app,
        Request::builder()
            .uri("/api/v1/auth/oidc/login")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::TEMPORARY_REDIRECT);
    let auth_url = loc.expect("authorize redirect");
    assert!(auth_url.contains("/authorize?"));

    let auth_q = parse_query(&auth_url);
    suitrun::tls::ensure_crypto_provider();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let idp_res = client.get(&auth_url).send().await.unwrap();
    assert_eq!(idp_res.status(), StatusCode::TEMPORARY_REDIRECT);
    let callback = idp_res
        .headers()
        .get(reqwest::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(callback.contains("/api/v1/auth/oidc/callback?"));
    let cb_q = parse_query(&callback);
    assert_eq!(cb_q.get("state"), auth_q.get("state"));

    let path = {
        let url = url::Url::parse(&callback).unwrap();
        format!("{}?{}", url.path(), url.query().unwrap_or(""))
    };
    let (st, loc, _) = json(
        &app,
        Request::builder().uri(path).body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::TEMPORARY_REDIRECT,
        "callback should succeed"
    );
    let dest = loc.expect("spa redirect");
    assert!(dest.starts_with("http://suitrun.test/login#token="));
    assert!(!dest.contains("csrf_token="));
}

async fn seed_state(pool: &sqlx::PgPool, state: &str, nonce: &str, verifier: &str) {
    sqlx::query(
        r#"
        INSERT INTO oidc_login_states (state, nonce, pkce_verifier, expires_at)
        VALUES ($1, $2, $3, now() + interval '10 minutes')
        "#,
    )
    .bind(state)
    .bind(nonce)
    .bind(verifier)
    .execute(pool)
    .await
    .unwrap();
}

fn put_code(idp: &IdpState, code: &str, nonce: &str, mode: TokenMode) {
    idp.codes
        .lock()
        .unwrap()
        .insert(code.to_string(), (nonce.to_string(), mode));
}

async fn callback_status(app: &Router, code: &str, state: &str) -> StatusCode {
    callback(app, code, state).await.0
}

async fn callback(app: &Router, code: &str, state: &str) -> (StatusCode, Option<String>, Value) {
    let uri = format!("/api/v1/auth/oidc/callback?code={code}&state={state}");
    json(
        app,
        Request::builder().uri(uri).body(Body::empty()).unwrap(),
    )
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn oidc_rejects_tampered_expired_wrong_nonce_and_replay(pool: sqlx::PgPool) {
    let (issuer, idp, _h) = start_idp().await;
    let app = boot(pool.clone(), &issuer).await;

    seed_state(&pool, "s-tamper", "n-tamper", "verifier").await;
    put_code(&idp, "c-tamper", "n-tamper", TokenMode::Tampered);
    assert_eq!(
        callback_status(&app, "c-tamper", "s-tamper").await,
        StatusCode::BAD_REQUEST
    );

    seed_state(&pool, "s-exp", "n-exp", "verifier").await;
    put_code(&idp, "c-exp", "n-exp", TokenMode::Expired);
    assert_eq!(
        callback_status(&app, "c-exp", "s-exp").await,
        StatusCode::BAD_REQUEST
    );

    seed_state(&pool, "s-nonce", "n-expected", "verifier").await;
    put_code(&idp, "c-nonce", "n-expected", TokenMode::WrongNonce);
    assert_eq!(
        callback_status(&app, "c-nonce", "s-nonce").await,
        StatusCode::BAD_REQUEST
    );

    seed_state(&pool, "s-replay", "n-replay", "verifier").await;
    put_code(&idp, "c-replay", "n-replay", TokenMode::Good);
    assert_eq!(
        callback_status(&app, "c-replay", "s-replay").await,
        StatusCode::TEMPORARY_REDIRECT
    );
    put_code(&idp, "c-replay-2", "n-replay", TokenMode::Good);
    assert_eq!(
        callback_status(&app, "c-replay-2", "s-replay").await,
        StatusCode::BAD_REQUEST
    );

    put_code(&idp, "c-badstate", "n", TokenMode::Good);
    assert_eq!(
        callback_status(&app, "c-badstate", "no-such-state").await,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn oidc_allowlist_lookalikes_unverified_and_existing_link(pool: sqlx::PgPool) {
    let (issuer, idp, _h) = start_idp().await;
    let (app, state) = boot_with_domains(pool.clone(), &issuer, vec!["acme.io".into()]).await;

    for (email, label) in [
        ("x@evil-acme.io", "evil-acme"),
        ("x@acme.io.evil.com", "suffix"),
        ("x@sub.acme.io", "subdomain"),
        ("x@acme.io.", "trailing-dot"),
    ] {
        let st = format!("s-{label}");
        let code = format!("c-{label}");
        seed_state(&pool, &st, "n", "verifier").await;
        put_code(
            &idp,
            &code,
            "n",
            TokenMode::Profile {
                email,
                email_verified: true,
                sub: label,
            },
        );
        let (status, loc, _) = callback(&app, &code, &st).await;
        assert_eq!(status, StatusCode::TEMPORARY_REDIRECT, "{label}");
        let dest = loc.expect("redirect");
        assert!(
            dest.ends_with("/login#error=domain_not_allowed"),
            "{label}: {dest}"
        );
    }

    seed_state(&pool, "s-unver", "n-unver", "verifier").await;
    put_code(
        &idp,
        "c-unver",
        "n-unver",
        TokenMode::Profile {
            email: "dev@acme.io",
            email_verified: false,
            sub: "unver",
        },
    );
    assert_eq!(
        callback_status(&app, "c-unver", "s-unver").await,
        StatusCode::BAD_REQUEST
    );

    // Existing local user with off-list email still links.
    let pw = auth::hash_password("linked-pass-12").unwrap();
    sqlx::query(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ('legacy@other.com', 'Legacy', $1, '00000000-0000-4000-8000-000000000003', 'local')
        "#,
    )
    .bind(pw)
    .execute(&state.db)
    .await
    .unwrap();

    seed_state(&pool, "s-link", "n-link", "verifier").await;
    put_code(
        &idp,
        "c-link",
        "n-link",
        TokenMode::Profile {
            email: "legacy@other.com",
            email_verified: true,
            sub: "link-sub",
        },
    );
    let (status, loc, _) = callback(&app, "c-link", "s-link").await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT, "{loc:?}");
    let dest = loc.expect("spa");
    assert!(dest.contains("/login#token="), "{dest}");
    let linked: Option<String> =
        sqlx::query_scalar("SELECT oidc_subject FROM users WHERE email = 'legacy@other.com'")
            .fetch_one(&state.db)
            .await
            .unwrap();
    assert_eq!(linked.as_deref(), Some("link-sub"));

    // Allowed-domain first login provisions a new tester.
    seed_state(&pool, "s-ok", "n-ok", "verifier").await;
    put_code(
        &idp,
        "c-ok",
        "n-ok",
        TokenMode::Profile {
            email: "dev@acme.io",
            email_verified: true,
            sub: "acme-dev",
        },
    );
    let (status, loc, _) = callback(&app, "c-ok", "s-ok").await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT, "{loc:?}");
    let dest = loc.expect("spa");
    assert!(dest.contains("/login#token="), "{dest}");
    let email: String =
        sqlx::query_scalar("SELECT email FROM users WHERE oidc_subject = 'acme-dev'")
            .fetch_one(&state.db)
            .await
            .unwrap();
    assert_eq!(email, "dev@acme.io");
}
