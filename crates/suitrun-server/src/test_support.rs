//! Shared HTTP helpers for crate integration tests.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State as AxumState;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::config::{AiConfig, Config};
use crate::state::AppState;

pub fn cfg(dir: &Path, ai: AiConfig) -> Config {
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        jwt_secret: "test-secret".into(),
        attachment_dir: dir.to_path_buf(),
        web_dist: None,
        oidc_issuer: None,
        oidc_client_id: None,
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        ai,
    }
}

pub async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    (
        status,
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        },
    )
}

pub fn auth(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(body) = body {
        b.header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    }
}

#[derive(Clone)]
struct MockOpenAi {
    hits: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Value>>>,
    body: Value,
}

/// OpenAI-compatible chat/completions mock. Returns base URL ending in `/v1`.
pub async fn mock_openai(body: Value) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<Value>>>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let state = MockOpenAi {
        hits: hits.clone(),
        requests: requests.clone(),
        body,
    };
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |AxumState(state): AxumState<MockOpenAi>, Json(req): Json<Value>| async move {
                    state.hits.fetch_add(1, Ordering::SeqCst);
                    state.requests.lock().unwrap().push(req);
                    Json(json!({"choices":[{"message":{"content": state.body.to_string()}}]}))
                        .into_response()
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v1"), hits, requests)
}

pub async fn boot(pool: sqlx::PgPool, dir: &Path, ai: AiConfig) -> (AppState, Router, String) {
    let state = AppState::new(pool, cfg(dir, ai));
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router(state.clone());
    let (_, login) = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"email":"admin@suitrun.local","password":"adminadmin"}"#,
            ))
            .unwrap(),
    )
    .await;
    let token = login["token"].as_str().unwrap().to_string();
    (state, app, token)
}

/// One case + open run + failed result via the HTTP API. Returns `run_id`.
pub async fn seed_failed_run(app: &Router, token: &str) -> Uuid {
    let key = format!("t{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        app,
        auth(
            "POST",
            "/projects",
            token,
            Some(&format!(r#"{{"key":"{key}","name":"T"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, folders) = send(
        app,
        auth("GET", &format!("/projects/{pid}/folders"), token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let (st, _) = send(
        app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            token,
            Some(&format!(r#"{{"folder_id":"{folder}","title":"login"}}"#)),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, run) = send(
        app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = run["id"].as_str().unwrap();
    let (_, tests) = send(
        app,
        auth("GET", &format!("/runs/{run_id}/tests"), token, None),
    )
    .await;
    let tid = tests["items"][0]["id"].as_str().unwrap();
    let body = json!({
        "status": "failed",
        "raw_failure": {
            "type": "AssertionError",
            "message": "Expected 200 got 500",
            "stack": "at LoginPage.submit(LoginPage.ts:42)"
        }
    });
    let (st, res) = send(
        app,
        auth(
            "POST",
            &format!("/tests/{tid}/results"),
            token,
            Some(&body.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{res}");
    Uuid::parse_str(run_id).unwrap()
}
