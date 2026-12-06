use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State as AxumState;
use axum::http::Request;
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
use crate::state::{self, AppState};
use crate::triage;

#[test]
fn validate_and_serde() {
    let text = "Expected 200 got 500";
    let ok = LabelSuggestion {
        label: Label::ProductBug,
        confidence: 0.8,
        evidence: vec!["Expected 200".into()],
        rationale: "a".into(),
        suggested_action: SuggestedAction::FileDefect,
    };
    assert!(labeling::validate_suggestion(&ok, text).is_ok());
    let mut bad = ok.clone();
    bad.confidence = 2.0;
    assert!(labeling::validate_suggestion(&bad, text).is_err());
    bad = ok.clone();
    bad.evidence.clear();
    assert!(labeling::validate_suggestion(&bad, text).is_err());
    bad = ok;
    bad.evidence = vec!["nope".into()];
    assert!(labeling::validate_suggestion(&bad, text).is_err());
    assert!(serde_json::from_str::<LabelSuggestion>(
        r#"{"label":"weird","confidence":0.5,"evidence":["x"],"rationale":"r","suggested_action":"file_defect"}"#
    )
    .is_err());
}

async fn seed_run(pool: &PgPool) -> Uuid {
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
        "INSERT INTO cases (project_id, folder_id, title, external_key) VALUES ($1,$2,'login',$3) RETURNING id",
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
        "INSERT INTO tests (run_id, case_id, case_version_id) VALUES ($1,$2,$3) RETURNING id",
    )
    .bind(run_id)
    .bind(case_id)
    .bind(version_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO results (test_id, status, comment, raw_failure) VALUES ($1,'failed','boom',$2)",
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

async fn mock_ai(body: Value) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let state = (hits.clone(), body);
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |AxumState((hits, body)): AxumState<(Arc<AtomicUsize>, Value)>| async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"choices":[{"message":{"content": body.to_string()}}]}))
                        .into_response()
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v1"), hits)
}

db_test!(labeling_outage_cache_override_audit, |pool, dir| {
    let http = state::http_client();
    let suggestion = LabelSuggestion {
        label: Label::AutomationIssue,
        confidence: 0.91,
        evidence: vec!["Expected 200 got 500".into()],
        rationale: "locator".into(),
        suggested_action: SuggestedAction::FixTest,
    };

    let run = seed_run(&pool).await;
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
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM cluster_labels")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );

    let (base_url, hits) = mock_ai(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "fixture".into(),
        ..AiConfig::default()
    };

    let run1 = seed_run(&pool).await;
    triage::triage_run(&pool, run1).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run1).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run1)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (label, raw): (String, Option<Value>) =
        sqlx::query_as("SELECT label, raw_response FROM cluster_labels WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(label, "automation_issue");
    assert!(raw.is_some());

    let run2 = seed_run(&pool).await;
    triage::triage_run(&pool, run2).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run2).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let cluster2: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run2)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(sqlx::query_scalar::<_, Option<Value>>(
        "SELECT raw_response FROM cluster_labels WHERE cluster_id = $1",
    )
    .bind(cluster2)
    .fetch_one(&pool)
    .await
    .unwrap()
    .is_none());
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

    let state = AppState::new(
        pool.clone(),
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
        },
    );
    auth::bootstrap_admin(&state).await.unwrap();
    let admin: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("admin@suitrun.local")
        .fetch_one(&pool)
        .await
        .unwrap();
    labeling::override_label(&pool, cluster_id, admin, Label::ProductBug, "real")
        .await
        .unwrap();

    let app = api::router().with_state(state);
    let login = {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"email":"admin@suitrun.local","password":"adminadmin"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let token = login["token"].as_str().unwrap();
    let detail = {
        let res = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/clusters/{cluster_id}"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    assert_eq!(detail["cluster"]["effective_label"], "product_bug");
    assert_eq!(detail["cluster"]["label_source"], "human");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_events WHERE action = ANY($1::text[]) AND entity_id = $2",
        )
        .bind(
            &[
                labeling::LABEL_MODEL_ACTION,
                labeling::LABEL_OVERRIDE_ACTION
            ][..]
        )
        .bind(cluster_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        2
    );
});
