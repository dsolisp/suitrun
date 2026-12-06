//! Labeling integration: outage, cache, override API, audit (issue #8).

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
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::config::{AiConfig, Config};
use crate::labeling::{self, Label, LabelSuggestion, SuggestedAction, PROMPT_VERSION};
use crate::state::AppState;
use crate::triage;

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

async fn seed_failed_run(pool: &PgPool) -> Uuid {
    let key = format!("l{}", &Uuid::new_v4().simple().to_string()[..8]);
    let project_id: Uuid =
        sqlx::query_scalar("INSERT INTO projects (key, name) VALUES ($1, 'L') RETURNING id")
            .bind(&key)
            .fetch_one(pool)
            .await
            .unwrap();
    let folder_id: Uuid = sqlx::query_scalar(
        "INSERT INTO folders (project_id, name, position) VALUES ($1, 'root', 0) RETURNING id",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let case_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO cases (project_id, folder_id, title, external_key)
           VALUES ($1, $2, 'login', $3) RETURNING id"#,
    )
    .bind(project_id)
    .bind(folder_id)
    .bind(format!("ext-{key}"))
    .fetch_one(pool)
    .await
    .unwrap();
    let version_id: Uuid = sqlx::query_scalar(
        "INSERT INTO case_versions (case_id, version) VALUES ($1, 1) RETURNING id",
    )
    .bind(case_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO runs (project_id, name, status) VALUES ($1, 'r', 'closed') RETURNING id",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let test_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tests (run_id, case_id, case_version_id) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(run_id)
    .bind(case_id)
    .bind(version_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO results (test_id, status, comment, raw_failure)
           VALUES ($1, 'failed', 'boom', $2)"#,
    )
    .bind(test_id)
    .bind(json!({
        "type": "AssertionError",
        "message": "Expected 200 got 500",
        "stack": "at LoginPage.submit(LoginPage.ts:42)"
    }))
    .execute(pool)
    .await
    .unwrap();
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

async fn http_json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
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

db_test!(labeling_outage_cache_override_audit, |pool, dir| {
    let http = crate::state::http_client();

    let run = seed_failed_run(&pool).await;
    triage::triage_run(&pool, run).await.unwrap();
    labeling::label_run(
        &pool,
        &http,
        &AiConfig {
            enabled: true,
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "down".into(),
            ..AiConfig::default()
        },
        run,
    )
    .await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let labels: i64 = sqlx::query_scalar("SELECT count(*) FROM cluster_labels")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(labels, 0);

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

    let run1 = seed_failed_run(&pool).await;
    triage::triage_run(&pool, run1).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run1).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let cluster_id: Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run1)
            .fetch_one(&pool)
            .await
            .unwrap();
    let label: String =
        sqlx::query_scalar("SELECT label FROM cluster_labels WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(label, "automation_issue");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
        )
        .bind(labeling::LABEL_MODEL_ACTION)
        .bind(cluster_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM label_cache WHERE model = $1 AND prompt_version = $2",
        )
        .bind("fixture")
        .bind(PROMPT_VERSION)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );

    let run2 = seed_failed_run(&pool).await;
    triage::triage_run(&pool, run2).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run2).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let state = AppState::new(pool.clone(), cfg(&dir, ai));
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router().with_state(state);
    let (_, login) = http_json(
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
    let (st, _) = http_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/clusters/{cluster_id}/override"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"label":"product_bug","rationale":"real defect"}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, detail) = http_json(
        &app,
        Request::builder()
            .method("GET")
            .uri(format!("/clusters/{cluster_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(detail["cluster"]["effective_label"], "product_bug");
    assert_eq!(detail["cluster"]["label_source"], "human");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
        )
        .bind(labeling::LABEL_OVERRIDE_ACTION)
        .bind(cluster_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
});
