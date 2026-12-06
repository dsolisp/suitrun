//! Labeling integration: cache, override precedence, audit, AI outage (issue #8).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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
use crate::jobs::{self, WorkerClients};
use crate::labeling::{self, Label, LabelSuggestion, SuggestedAction, PROMPT_VERSION};
use crate::state::{self, AppState};

fn cfg(dir: &std::path::Path, ai: AiConfig) -> Config {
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

async fn json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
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

fn authed(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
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

async fn login(app: &Router) -> String {
    let (_, body) = json(
        app,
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
    body["token"].as_str().unwrap().to_string()
}

async fn seed_failed_closed_run(app: &Router, token: &str) -> String {
    let key = format!("l{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = json(
        app,
        authed(
            "POST",
            "/projects",
            token,
            Some(&format!(r#"{{"key":"{key}","name":"L"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, folders) = json(
        app,
        authed("GET", &format!("/projects/{pid}/folders"), token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let (_, case) = json(
        app,
        authed(
            "POST",
            &format!("/projects/{pid}/cases"),
            token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"login fails","template":"text"}}"#
            )),
        ),
    )
    .await;
    let case_id = case["id"].as_str().unwrap();
    let (_, run) = json(
        app,
        authed(
            "POST",
            &format!("/projects/{pid}/runs"),
            token,
            Some(&format!(
                r#"{{"name":"r1","case_ids":["{case_id}"],"include_all":false}}"#
            )),
        ),
    )
    .await;
    let run_id = run["id"].as_str().unwrap().to_string();
    let (_, tests) = json(
        app,
        authed("GET", &format!("/runs/{run_id}/tests"), token, None),
    )
    .await;
    let test_id = tests["items"][0]["id"].as_str().unwrap();
    let body = json!({
        "status": "failed",
        "comment": "boom",
        "raw_failure": {
            "type": "AssertionError",
            "message": "Expected 200 got 500",
            "stack": "at LoginPage.submit(LoginPage.ts:42)"
        }
    });
    assert_eq!(
        json(
            app,
            authed(
                "POST",
                &format!("/tests/{test_id}/results"),
                token,
                Some(&body.to_string()),
            ),
        )
        .await
        .0,
        StatusCode::CREATED
    );
    assert_eq!(
        json(
            app,
            authed(
                "PUT",
                &format!("/runs/{run_id}"),
                token,
                Some(r#"{"status":"closed"}"#),
            ),
        )
        .await
        .0,
        StatusCode::OK
    );
    run_id
}

async fn mock_chat(content: Value) -> (SocketAddr, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let state = (hits.clone(), content);
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |AxumState((hits, content)): AxumState<(Arc<AtomicUsize>, Value)>| async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "choices": [{"message": {"content": content.to_string()}}]
                    }))
                    .into_response()
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, hits)
}

db_test!(labeling_outage_cache_override_audit, |pool, dir| {
    // --- AI down: clusters still form, labels pending ---
    let down = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:9/v1".into(),
        model: "down".into(),
        ..AiConfig::default()
    };
    let state = AppState::new(pool.clone(), cfg(&dir, down.clone()));
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router().with_state(state);
    let token = login(&app).await;
    let run_down = seed_failed_closed_run(&app, &token).await;
    let http = state::http_client();
    assert_eq!(
        jobs::run_once(
            &pool,
            WorkerClients {
                http: http.clone(),
                ai: down
            },
            10
        )
        .await
        .unwrap(),
        1
    );
    let (_, clusters) = json(
        &app,
        authed("GET", &format!("/runs/{run_down}/clusters"), &token, None),
    )
    .await;
    assert_eq!(clusters["items"][0]["label_status"], "pending");
    assert!(clusters["items"][0]["effective_label"].is_null());

    // --- Fixture model: label + cache hit + override + audit ---
    let suggestion = LabelSuggestion {
        label: Label::AutomationIssue,
        confidence: 0.91,
        evidence: vec!["Expected 200 got 500".into()],
        rationale: "locator".into(),
        suggested_action: SuggestedAction::FixTest,
    };
    let (addr, hits) = mock_chat(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url: format!("http://{addr}/v1"),
        model: "fixture".into(),
        ..AiConfig::default()
    };
    let state = AppState::new(pool.clone(), cfg(&dir, ai.clone()));
    let app = api::router().with_state(state);
    let run1 = seed_failed_closed_run(&app, &token).await;
    let clients = WorkerClients {
        http: http.clone(),
        ai: ai.clone(),
    };
    assert_eq!(jobs::run_once(&pool, clients.clone(), 10).await.unwrap(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let (_, clusters) = json(
        &app,
        authed("GET", &format!("/runs/{run1}/clusters"), &token, None),
    )
    .await;
    let cluster_id = clusters["items"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(clusters["items"][0]["effective_label"], "automation_issue");
    assert_eq!(clusters["items"][0]["label_source"], "model");
    assert_eq!(clusters["items"][0]["label_status"], "labeled");

    let model_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
    )
    .bind(labeling::LABEL_MODEL_ACTION)
    .bind(Uuid::parse_str(&cluster_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(model_audits, 1);
    let cache: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM label_cache WHERE model = $1 AND prompt_version = $2",
    )
    .bind("fixture")
    .bind(PROMPT_VERSION)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cache, 1);

    let run2 = seed_failed_closed_run(&app, &token).await;
    assert_eq!(jobs::run_once(&pool, clients, 10).await.unwrap(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let (_, clusters2) = json(
        &app,
        authed("GET", &format!("/runs/{run2}/clusters"), &token, None),
    )
    .await;
    assert_eq!(clusters2["items"][0]["effective_label"], "automation_issue");

    let (st, _) = json(
        &app,
        authed(
            "POST",
            &format!("/clusters/{cluster_id}/override"),
            &token,
            Some(r#"{"label":"product_bug","rationale":"real defect"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, detail) = json(
        &app,
        authed("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
    assert_eq!(detail["cluster"]["effective_label"], "product_bug");
    assert_eq!(detail["cluster"]["label_source"], "human");

    let override_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
    )
    .bind(labeling::LABEL_OVERRIDE_ACTION)
    .bind(Uuid::parse_str(&cluster_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(override_audits, 1);
});
