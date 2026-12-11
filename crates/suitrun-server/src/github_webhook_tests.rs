//! #112 GitHub issue-from-cluster and #113 Slack/Discord + run.triaged.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AiConfig;
use crate::jobs::{self, WorkerClients};
use crate::state;
use crate::test_support::{auth, boot, boot_config, cfg, seed_failed_run, send};
use crate::triage;
use crate::webhooks::{
    chat_notification_text, format_delivery_bytes, sign_payload, validate_webhook_format,
};

#[test]
fn webhook_format_validation() {
    assert_eq!(validate_webhook_format("json").unwrap(), "json");
    assert_eq!(validate_webhook_format("").unwrap(), "json");
    assert_eq!(validate_webhook_format("slack").unwrap(), "slack");
    assert_eq!(validate_webhook_format("discord").unwrap(), "discord");
    assert!(validate_webhook_format("teams").is_err());
}

#[test]
fn chat_text_for_triaged_and_closed() {
    let triaged = chat_notification_text(
        "run.triaged",
        &json!({
            "payload": {
                "run_name": "nightly",
                "cluster_count": 2,
                "new_signature_count": 1,
                "by_status": {"failed": 2},
                "run_url": "http://suitrun.test/runs/x/triage"
            }
        }),
    );
    assert!(triaged.contains("nightly"));
    assert!(triaged.contains("2 clusters"));
    assert!(triaged.contains("1 new signatures"));
    assert!(triaged.contains("http://suitrun.test/runs/x/triage"));

    let closed = chat_notification_text(
        "run.updated",
        &json!({"payload": {"run_id": "abc", "status": "closed"}}),
    );
    assert!(closed.contains("closed"));
    assert!(closed.contains("abc"));

    let other = chat_notification_text("result.created", &json!({"payload": {}}));
    assert_eq!(other, "Suitrun event: result.created");
}

#[test]
fn format_delivery_bytes_shapes() {
    let envelope = json!({
        "event": "run.triaged",
        "payload": {
            "run_name": "ci",
            "cluster_count": 1,
            "new_signature_count": 0,
            "by_status": {"failed": 1},
            "run_url": "http://suitrun.test/r"
        }
    });
    let slack: Value =
        serde_json::from_slice(&format_delivery_bytes("slack", "run.triaged", &envelope).unwrap())
            .unwrap();
    assert!(slack.get("text").is_some());
    assert!(slack.get("event").is_none());

    let discord: Value = serde_json::from_slice(
        &format_delivery_bytes("discord", "run.triaged", &envelope).unwrap(),
    )
    .unwrap();
    assert!(discord.get("content").is_some());

    let raw: Value =
        serde_json::from_slice(&format_delivery_bytes("json", "run.triaged", &envelope).unwrap())
            .unwrap();
    assert_eq!(raw["event"], "run.triaged");
    let body = serde_json::to_vec(&raw).unwrap();
    assert!(sign_payload("s", &body).starts_with("sha256="));
}

#[derive(Clone)]
struct GhMock {
    hits: Arc<AtomicUsize>,
    last_body: Arc<std::sync::Mutex<Value>>,
}

async fn mock_github() -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Value>>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let last_body = Arc::new(std::sync::Mutex::new(Value::Null));
    let state = GhMock {
        hits: hits.clone(),
        last_body: last_body.clone(),
    };
    let app = Router::new()
        .route(
            "/repos/{owner}/{repo}/issues",
            post(
                |AxumState(state): AxumState<GhMock>, Json(body): Json<Value>| async move {
                    state.hits.fetch_add(1, Ordering::SeqCst);
                    *state.last_body.lock().unwrap() = body.clone();
                    (
                        StatusCode::CREATED,
                        Json(json!({
                            "html_url": "https://github.com/acme/app/issues/7",
                            "title": body["title"].as_str().unwrap_or("t"),
                            "number": 7
                        })),
                    )
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), hits, last_body)
}

db_test!(
    github_issue_from_cluster_records_defect_once,
    |pool, dir| {
        let (gh_base, hits, last_body) = mock_github().await;
        let mut config = cfg(&dir, AiConfig::default());
        config.github_token = Some("ghs_test_token_not_logged".into());
        config.github_api_base = gh_base;
        let (_state, app, token) = boot_config(pool.clone(), config).await;

        let run = seed_failed_run(&app, &token).await;
        triage::triage_run(&pool, run).await.unwrap();
        let cluster_id: Uuid =
            sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
                .bind(run)
                .fetch_one(&pool)
                .await
                .unwrap();
        let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
            .bind(run)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE projects SET github_repo = 'acme/app' WHERE id = $1")
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();

        let (st, defect) = send(
            &app,
            auth(
                "POST",
                &format!("/clusters/{cluster_id}/defects/github"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{defect}");
        assert_eq!(defect["url"], "https://github.com/acme/app/issues/7");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let body = last_body.lock().unwrap().clone();
        let md = body["body"].as_str().unwrap();
        assert!(md.contains("## Failure"));
        assert!(md.contains("## Affected cases"));
        assert!(md.contains("Suitrun"));
        assert!(!md.contains("ghs_test_token"));
        assert!(!serde_json::to_string(&defect).unwrap().contains("ghs_test"));

        let (st, again) = send(
            &app,
            auth(
                "POST",
                &format!("/clusters/{cluster_id}/defects/github"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT, "{again}");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "second call must not hit GitHub"
        );

        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_events WHERE action = 'triage.defect.github'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
    }
);

db_test!(github_unconfigured_is_clear_error, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (st, body) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/defects/github"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["detail"]
            .as_str()
            .unwrap_or("")
            .contains("SUITRUN_GITHUB_TOKEN"),
        "{body}"
    );
});

db_test!(webhook_format_persists_and_json_default, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let key = format!("w{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"W"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();

    let (st, bad) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/x","format":"teams"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");

    let (st, created) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/slack","secret":"s3cret","events":["run.triaged"],"format":"slack"}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    assert_eq!(created["format"], "slack");

    let (st, list) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/webhooks"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["format"], "slack");
    assert!(list["items"][0].get("secret").is_none());

    let (st, j) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/json","events":["run.updated"]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{j}");
    assert_eq!(j["format"], "json");
});

db_test!(run_triaged_emitted_once_after_triage_job, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let run = seed_failed_run(&app, &token).await;
    let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, format, is_active)
        VALUES ($1, 'https://hooks.example.com/t', 's', ARRAY['run.triaged'], 'json', TRUE)
        "#,
    )
    .bind(project_id)
    .execute(&pool)
    .await
    .unwrap();

    jobs::enqueue_triage(&pool, run).await.unwrap();
    let http = state::http_client();
    let clients = WorkerClients::for_tests(http, dir.clone());
    assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 1);

    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE event = 'run.triaged'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(n, 1);

    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM job_queue WHERE kind = 'webhook_delivery' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload["event"], "run.triaged");
    let body = &payload["body"];
    assert_eq!(body["event"], "run.triaged");
    assert!(body["payload"]["cluster_count"].as_i64().unwrap() >= 1);
    assert!(body["payload"].get("new_signature_count").is_some());
    assert!(body["payload"].get("by_status").is_some());
});
