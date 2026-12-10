//! Project-scoped API tokens (#85) and admin/OIDC allowlist (#87).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use suitrun::api;
use suitrun::auth::{self, hash_password, hash_token};
use suitrun::config::Config;
use suitrun::state::AppState;

fn config() -> Config {
    let dir = std::env::temp_dir().join(format!("suitrun-authz-{}", Uuid::new_v4()));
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
        ai: Default::default(),
    }
}

async fn json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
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

fn req(method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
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

async fn boot(pool: PgPool) -> (Router, AppState, String) {
    let state = AppState::new(pool, config());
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

async fn create_project(app: &Router, session: &str, key: &str) -> Uuid {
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

async fn mint(
    app: &Router,
    session: &str,
    scopes: &[&str],
    project_id: Option<Uuid>,
) -> (Uuid, String) {
    let mut body = json!({"name":"t","scopes": scopes});
    if let Some(pid) = project_id {
        body["project_id"] = json!(pid);
    }
    let (status, tok) = json(app, req("POST", "/auth/tokens", Some(session), Some(body))).await;
    assert_eq!(status, StatusCode::CREATED, "{tok}");
    assert!(tok["token"].as_str().unwrap().len() >= 32);
    (
        Uuid::parse_str(tok["id"].as_str().unwrap()).unwrap(),
        tok["token"].as_str().unwrap().to_string(),
    )
}

#[sqlx::test(migrations = "./migrations")]
async fn project_bound_token_forbidden_on_other_project(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "projA").await;
    let b = create_project(&app, &session, "projB").await;
    let (_id, bound) = mint(&app, &session, &["cases.read", "cases.write"], Some(a)).await;
    let (_id, unbound) = mint(&app, &session, &["cases.read"], None).await;

    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{a}"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, body) = json(
        &app,
        req("GET", &format!("/projects/{b}"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{b}/cases"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{b}"), Some(&unbound), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{a}"), Some(&unbound), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn token_secret_hashed_and_revocation_blocks_use(pool: PgPool) {
    let (app, state, session) = boot(pool).await;
    let (id, raw) = mint(&app, &session, &["cases.read"], None).await;
    let stored: String = sqlx::query_scalar("SELECT token_hash FROM api_tokens WHERE id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_ne!(stored, raw);
    assert_eq!(stored, hash_token(&raw));

    let (st, _) = json(&app, req("GET", "/projects", Some(&raw), None)).await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = json(
        &app,
        req(
            "DELETE",
            &format!("/auth/tokens/{id}"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = json(&app, req("GET", "/projects", Some(&raw), None)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_patch_role_and_deactivate_blocks_login_and_tokens(pool: PgPool) {
    let (app, state, admin_session) = boot(pool.clone()).await;

    let pw = hash_password("tester-pass-12").unwrap();
    let user_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ('tester@suitrun.local', 'Tester', $1, '00000000-0000-4000-8000-000000000003', 'local')
        RETURNING id
        "#,
    )
    .bind(pw)
    .fetch_one(&state.db)
    .await
    .unwrap();

    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(&admin_session),
            Some(json!({"role":"viewer"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["role"], "viewer");
    assert_eq!(body["is_active"], true);

    let (st, login) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"tester@suitrun.local","password":"tester-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{login}");
    let user_session = login["token"].as_str().unwrap().to_string();
    let (_tid, user_token) = mint(&app, &user_session, &["cases.read"], None).await;

    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(&admin_session),
            Some(json!({"is_active": false})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["is_active"], false);

    let (st, _) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"tester@suitrun.local","password":"tester-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = json(&app, req("GET", "/projects", Some(&user_session), None)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = json(&app, req("GET", "/projects", Some(&user_token), None)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(&admin_session),
            Some(json!({"is_active": true, "role":"tester"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["is_active"], true);
    assert_eq!(body["role"], "tester");

    // Non-admin cannot patch.
    let (st, login) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"tester@suitrun.local","password":"tester-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{login}");
    let tester = login["token"].as_str().unwrap();
    let (st, _) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(tester),
            Some(json!({"role":"admin"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let admin_id: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
            .fetch_one(&state.db)
            .await
            .unwrap();
    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{admin_id}"),
            Some(&admin_session),
            Some(json!({"is_active": false})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
}
