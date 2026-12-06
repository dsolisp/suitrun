//! Labeling adapter: schema, cache, override precedence, audit (issue #8).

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
use crate::jobs;
use crate::labeling::{self, LabelSuggestion, PROMPT_VERSION};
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

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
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

fn auth(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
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

struct MockAi {
    hits: Arc<AtomicUsize>,
    addr: SocketAddr,
}

async fn start_mock(content: Value) -> MockAi {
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
    MockAi { hits, addr }
}

async fn seed_closed_run(app: &Router, token: &str) -> (String, String) {
    let key = format!("l{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        app,
        auth(
            "POST",
            "/projects",
            token,
            Some(&format!(r#"{{"key":"{key}","name":"L"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let (_, folders) = send(
        app,
        auth("GET", &format!("/projects/{pid}/folders"), token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let (_, case) = send(
        app,
        auth(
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
    let (_, run) = send(
        app,
        auth(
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
    let (_, tests) = send(
        app,
        auth("GET", &format!("/runs/{run_id}/tests"), token, None),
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
    let (st, _) = send(
        app,
        auth(
            "POST",
            &format!("/tests/{test_id}/results"),
            token,
            Some(&body.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        send(
            app,
            auth(
                "PUT",
                &format!("/runs/{run_id}"),
                token,
                Some(r#"{"status":"closed"}"#)
            )
        )
        .await
        .0,
        StatusCode::OK
    );
    (pid, run_id)
}

db_test!(ai_down_still_clusters_and_keeps_server_up, |pool, dir| {
    let ai = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:9/v1".into(),
        model: "test-model".into(),
        ..AiConfig::default()
    };
    let state = AppState::new(pool.clone(), cfg(&dir, ai));
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router().with_state(state);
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
    let token = login["token"].as_str().unwrap();
    let (_, run_id) = seed_closed_run(&app, token).await;
    let http = state::http_client();
    assert_eq!(
        jobs::run_once(
            &pool,
            &http,
            &AiConfig {
                enabled: true,
                base_url: "http://127.0.0.1:9/v1".into(),
                model: "test-model".into(),
                ..AiConfig::default()
            },
            10
        )
        .await
        .unwrap(),
        1
    );
    let (st, clusters) = send(
        &app,
        auth("GET", &format!("/runs/{run_id}/clusters"), token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{clusters}");
    assert_eq!(clusters["items"].as_array().unwrap().len(), 1);
    assert_eq!(clusters["items"][0]["label_status"], "pending");
    assert!(clusters["items"][0]["effective_label"].is_null());
    let labels: i64 = sqlx::query_scalar("SELECT count(*) FROM cluster_labels")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(labels, 0);
});

db_test!(fixture_label_cache_override_and_audit, |pool, dir| {
    let suggestion = LabelSuggestion {
        label: "automation_issue".into(),
        confidence: 0.91,
        evidence: vec!["Expected 200 got 500".into()],
        rationale: "locator assertion".into(),
        suggested_action: "fix_test".into(),
    };
    let mock = start_mock(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url: format!("http://{}/v1", mock.addr),
        model: "fixture-model".into(),
        api_key: Some("test-key".into()),
        ..AiConfig::default()
    };
    let state = AppState::new(pool.clone(), cfg(&dir, ai.clone()));
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router().with_state(state);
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
    let token = login["token"].as_str().unwrap();
    let (_, run_id) = seed_closed_run(&app, token).await;
    let http = state::http_client();

    assert_eq!(jobs::run_once(&pool, &http, &ai, 10).await.unwrap(), 1);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let (st, clusters) = send(
        &app,
        auth("GET", &format!("/runs/{run_id}/clusters"), token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{clusters}");
    let cluster = &clusters["items"][0];
    let cluster_id = cluster["id"].as_str().unwrap();
    assert_eq!(cluster["effective_label"], "automation_issue");
    assert_eq!(cluster["label_source"], "model");
    assert_eq!(cluster["label_confidence"], 0.91);
    assert_eq!(cluster["suggested_action"], "fix_test");
    assert_eq!(cluster["label_model"], "fixture-model");
    assert_eq!(cluster["label_status"], "labeled");
    assert!(cluster["label_evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == "Expected 200 got 500"));

    let model_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
    )
    .bind(labeling::LABEL_MODEL_ACTION)
    .bind(Uuid::parse_str(cluster_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(model_audits, 1);

    let cache: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM label_cache WHERE model = $1 AND prompt_version = $2",
    )
    .bind("fixture-model")
    .bind(PROMPT_VERSION)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cache, 1);

    // Second run with same signature must hit cache (no extra HTTP).
    let (_, run_id2) = seed_closed_run(&app, token).await;
    assert_eq!(jobs::run_once(&pool, &http, &ai, 10).await.unwrap(), 1);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    let (st, clusters2) = send(
        &app,
        auth("GET", &format!("/runs/{run_id2}/clusters"), token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(clusters2["items"][0]["effective_label"], "automation_issue");
    assert_eq!(clusters2["items"][0]["label_status"], "labeled");

    let (st, overr) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/override"),
            token,
            Some(r#"{"label":"product_bug","rationale":"real defect"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{overr}");
    let (st, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["cluster"]["effective_label"], "product_bug");
    assert_eq!(detail["cluster"]["label_source"], "human");
    assert_eq!(detail["cluster"]["label_status"], "labeled");

    let override_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
    )
    .bind(labeling::LABEL_OVERRIDE_ACTION)
    .bind(Uuid::parse_str(cluster_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(override_audits, 1);

    // Result status must stay failed — labeling never hides failures.
    let failed: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM results r
        JOIN tests t ON t.id = r.test_id
        WHERE t.run_id = $1 AND r.status = 'failed'
        "#,
    )
    .bind(Uuid::parse_str(&run_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed, 1);
});
