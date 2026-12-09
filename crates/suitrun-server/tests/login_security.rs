//! Login rate limit (issue #35). Startup secret checks live in `config` unit tests.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use suitrun::api;
use suitrun::auth;
use suitrun::config::Config;
use suitrun::state::AppState;

fn test_config() -> Config {
    let dir = std::env::temp_dir().join(format!("suitrun-login-{}", uuid::Uuid::new_v4()));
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
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        ai: Default::default(),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn login_rate_limit_returns_429(pool: PgPool) {
    let state = AppState::new(pool, test_config());
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::serve_router(state);

    let ip = format!("203.0.113.{}", (uuid::Uuid::new_v4().as_u128() % 200) + 1);
    let mut saw_429 = false;
    for _ in 0..12 {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/login")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", &ip)
                    .body(Body::from(
                        json!({"email":"nobody@suitrun.local","password":"wrong"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let code = res.status();
        let _ = BodyExt::collect(res.into_body()).await;
        if code == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
        assert_eq!(code, StatusCode::UNAUTHORIZED, "unexpected {code}");
    }
    assert!(saw_429, "expected HTTP 429 after repeated failed logins");
}

#[sqlx::test(migrations = "./migrations")]
async fn login_email_is_case_insensitive(pool: PgPool) {
    let state = AppState::new(pool, test_config());
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router(state);

    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"email":"Admin@Suitrun.Local","password":"adminadmin"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["user"]["email"], "admin@suitrun.local");
    assert!(v["token"].as_str().is_some_and(|t| !t.is_empty()));
    assert!(v.get("csrf_token").is_none());
}
