//! Shared HTTP helpers for integration tests.

#![allow(dead_code)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use suitrun::api;
use suitrun::auth;
use suitrun::config::Config;
use suitrun::state::AppState;

const MULTIPART_BOUNDARY: &str = "----suitrun-test";

pub fn config() -> Config {
    let dir = std::env::temp_dir().join(format!("suitrun-it-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        attachment_dir: dir,
        web_dist: None,
        public_url: None,
        oidc_issuer: None,
        oidc_client_id: None,
        oidc_client_secret: None,
        oidc_allowed_domains: vec![],
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        github_token: None,
        github_api_base: "https://api.github.com".into(),
        ai: Default::default(),
    }
}

pub async fn json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

pub fn req(method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&v).unwrap()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

/// Multipart POST with text `fields` and an optional file part named `file`.
pub fn multipart_post(
    uri: &str,
    token: &str,
    fields: &[(&str, &str)],
    file: Option<(&str, &[u8])>,
) -> Request<Body> {
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend(
            format!(
                "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .into_bytes(),
        );
    }
    if let Some((filename, data)) = file {
        body.extend(
            format!(
                "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .into_bytes(),
        );
        body.extend_from_slice(data);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{MULTIPART_BOUNDARY}--\r\n").into_bytes());
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}"),
        )
        .body(Body::from(body))
        .unwrap()
}

pub async fn boot_with(pool: PgPool, cfg: Config) -> (Router, AppState, String) {
    let state = AppState::new(pool, cfg);
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router(state.clone());
    let (status, login) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"admin@suitrun.local","password":"adminadmin"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login}");
    (app, state, login["token"].as_str().unwrap().to_string())
}

pub async fn boot(pool: PgPool) -> (Router, AppState, String) {
    boot_with(pool, config()).await
}

pub async fn create_project(app: &Router, session: &str, key: &str) -> Uuid {
    let (status, body) = json(
        app,
        req(
            "POST",
            "/projects",
            Some(session),
            Some(json!({"key": key, "name": key})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Uuid::parse_str(body["id"].as_str().unwrap()).unwrap()
}

pub async fn mint(
    app: &Router,
    session: &str,
    scopes: &[&str],
    project_id: Option<Uuid>,
) -> (Uuid, String) {
    let body = json!({
        "name": "t",
        "scopes": scopes,
        "project_id": project_id,
    });
    let (status, tok) = json(app, req("POST", "/auth/tokens", Some(session), Some(body))).await;
    assert_eq!(status, StatusCode::CREATED, "{tok}");
    assert!(tok["token"].as_str().unwrap().len() >= 32);
    (
        Uuid::parse_str(tok["id"].as_str().unwrap()).unwrap(),
        tok["token"].as_str().unwrap().to_string(),
    )
}

/// Insert a local user for `role` (by name) and return `(user_id, session token)`.
pub async fn create_user_with_role(
    app: &Router,
    pool: &PgPool,
    email: &str,
    password: &str,
    role: &str,
) -> (Uuid, String) {
    let pw = auth::hash_password(password).unwrap();
    let user_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ($1, $2, $3, (SELECT id FROM roles WHERE name = $4), 'local')
        RETURNING id
        "#,
    )
    .bind(email)
    .bind(role)
    .bind(pw)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let (status, body) = json(
        app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email": email, "password": password})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (user_id, body["token"].as_str().unwrap().to_string())
}
