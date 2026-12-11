//! #112 GitHub issue-from-cluster and #113 Slack/Discord + run.triaged.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AiConfig;
use crate::jobs::{self, WorkerClients};
use crate::state::{self, AppState};
use crate::test_support::{auth, boot, boot_app, boot_config, cfg, seed_failed_run, send};
use crate::triage;
use crate::webhooks::{
    chat_notification_text, format_by_status, format_delivery_bytes, sign_payload,
    validate_webhook_format,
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
                "by_status": {"failed": 2, "passed": 10},
                "run_url": "http://suitrun.test/runs/x/triage"
            }
        }),
    );
    assert!(triaged.contains("nightly"));
    assert!(triaged.contains("2 clusters"));
    assert!(triaged.contains("1 new signatures"));
    assert!(triaged.contains("2 failed, 10 passed"));
    assert!(!triaged.contains("{\"failed\""));
    assert!(triaged.contains("http://suitrun.test/runs/x/triage"));
    assert_eq!(
        format_by_status(&json!({"failed": 2, "passed": 10})),
        "2 failed, 10 passed"
    );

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
            "run_name": "ci <!channel>",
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
    assert!(slack["text"].as_str().unwrap().contains("&lt;!channel&gt;"));
    assert!(slack.get("event").is_none());

    let discord: Value = serde_json::from_slice(
        &format_delivery_bytes("discord", "run.triaged", &envelope).unwrap(),
    )
    .unwrap();
    assert!(discord.get("content").is_some());
    assert_eq!(discord["allowed_mentions"]["parse"], json!([]));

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
    last_headers: Arc<std::sync::Mutex<HeaderMap>>,
    status: Arc<std::sync::Mutex<StatusCode>>,
    /// Artificial handler latency so concurrent clients overlap under `FOR UPDATE`.
    delay_ms: Arc<AtomicU64>,
}

async fn mock_github() -> (
    String,
    Arc<AtomicUsize>,
    Arc<std::sync::Mutex<Value>>,
    Arc<std::sync::Mutex<HeaderMap>>,
    Arc<std::sync::Mutex<StatusCode>>,
    Arc<AtomicU64>,
) {
    let hits = Arc::new(AtomicUsize::new(0));
    let last_body = Arc::new(std::sync::Mutex::new(Value::Null));
    let last_headers = Arc::new(std::sync::Mutex::new(HeaderMap::new()));
    let status = Arc::new(std::sync::Mutex::new(StatusCode::CREATED));
    let delay_ms = Arc::new(AtomicU64::new(0));
    let state = GhMock {
        hits: hits.clone(),
        last_body: last_body.clone(),
        last_headers: last_headers.clone(),
        status: status.clone(),
        delay_ms: delay_ms.clone(),
    };
    let app = Router::new()
        .route(
            "/repos/{owner}/{repo}/issues",
            post(
                |AxumState(state): AxumState<GhMock>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let delay = state.delay_ms.load(Ordering::SeqCst);
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    state.hits.fetch_add(1, Ordering::SeqCst);
                    *state.last_body.lock().unwrap() = body.clone();
                    *state.last_headers.lock().unwrap() = headers;
                    let status = *state.status.lock().unwrap();
                    if status.is_success() {
                        (
                            status,
                            Json(json!({
                                "html_url": "https://github.com/acme/app/issues/7",
                                "title": body["title"].as_str().unwrap_or("t"),
                                "number": 7
                            })),
                        )
                    } else {
                        (status, Json(json!({"message": "error"})))
                    }
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        format!("http://{addr}"),
        hits,
        last_body,
        last_headers,
        status,
        delay_ms,
    )
}

async fn boot_with_github(
    pool: sqlx::PgPool,
    dir: &std::path::Path,
    token: Option<&str>,
    gh_base: String,
) -> (AppState, axum::Router, String) {
    let mut config = cfg(dir, AiConfig::default());
    config.github_token = token.map(str::to_string);
    config.public_url = Some("http://suitrun.test".into());
    boot_app(AppState::new(pool, config).with_github_api_base(gh_base)).await
}

db_test!(
    github_issue_from_cluster_records_defect_once,
    |pool, dir| {
        let (gh_base, hits, last_body, last_headers, _, _) = mock_github().await;
        let (_state, app, token) = boot_with_github(
            pool.clone(),
            &dir,
            Some("ghs_test_token_not_logged"),
            gh_base,
        )
        .await;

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

        let headers = last_headers.lock().unwrap().clone();
        let authz = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(authz, "Bearer ghs_test_token_not_logged");
        assert_eq!(
            headers.get("accept").and_then(|v| v.to_str().ok()),
            Some("application/vnd.github+json")
        );
        assert_eq!(
            headers.get("user-agent").and_then(|v| v.to_str().ok()),
            Some("suitrun")
        );

        let body = last_body.lock().unwrap().clone();
        let md = body["body"].as_str().unwrap();
        assert!(md.contains("## Failure"));
        assert!(
            md.contains("Expected 200 got 500"),
            "seeded failure message must reach GitHub body: {md}"
        );
        assert!(
            md.contains("at LoginPage.submit(LoginPage.ts:42)"),
            "seeded stack line must reach GitHub body: {md}"
        );
        assert!(md.contains("## Affected cases"));
        assert!(md.contains("Open cluster"));
        assert!(md.contains(&format!("?cluster={cluster_id}")));
        assert!(md.contains("http://suitrun.test/runs/"));
        assert!(!md.contains("ghs_test_token"));
        assert!(!serde_json::to_string(&defect).unwrap().contains("ghs_test"));

        let after: Value = sqlx::query_scalar(
            "SELECT after FROM audit_events WHERE action = 'triage.defect.github' ORDER BY created_at DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(after["github_number"], 7);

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

db_test!(github_issue_caps_distinct_case_keys_at_20, |pool, dir| {
    use crate::test_support::seed_run_with_cases;

    let (gh_base, hits, last_body, _, _, _) = mock_github().await;
    let (_state, app, token) =
        boot_with_github(pool.clone(), &dir, Some("ghs_test_token"), gh_base).await;

    let titles: Vec<String> = (0..22).map(|i| format!("case-{i:02}")).collect();
    let title_refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let fx = seed_run_with_cases(&app, &token, &title_refs).await;
    let failure = json!({
        "status": "failed",
        "raw_failure": {
            "type": "AssertionError",
            "message": "same boom for cluster",
            "stack": "at boom(file.ts:1)"
        }
    });
    for c in &fx.cases {
        let (st, res) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{}/results", c.test_id),
                &token,
                Some(&failure.to_string()),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{res}");
    }
    // Duplicate result on the first case — same signature, must not double-count the key.
    let (st, res) = send(
        &app,
        auth(
            "POST",
            &format!("/tests/{}/results", fx.cases[0].test_id),
            &token,
            Some(&failure.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{res}");

    triage::triage_run(&pool, fx.run_id).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(fx.run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let member_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM result_cluster_members WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(member_count, 23, "22 cases + 1 duplicate result");
    sqlx::query("UPDATE projects SET github_repo = 'acme/app' WHERE id = $1")
        .bind(fx.project_id)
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
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let md = last_body.lock().unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    let listed: Vec<&str> = md
        .lines()
        .filter(|l| l.starts_with("- `") && l.ends_with('`'))
        .collect();
    assert_eq!(listed.len(), 20, "body keys: {listed:?}");
    let mut seen = std::collections::BTreeSet::new();
    for line in &listed {
        assert!(seen.insert(*line), "duplicate key line {line}");
    }
    assert!(
        md.contains("- _…and 2 more_"),
        "expected exact overflow count: {md}"
    );
});

db_test!(github_issue_concurrent_clicks_one_outbound, |pool, dir| {
    let (gh_base, hits, _, _, _, delay_ms) = mock_github().await;
    // Keep the first outbound in-flight long enough for the second request to
    // block on `FOR UPDATE` (instant mock replies let both miss the lock race).
    delay_ms.store(300, Ordering::SeqCst);
    let (_state, app, token) =
        boot_with_github(pool.clone(), &dir, Some("ghs_test_token"), gh_base).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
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

    let path = format!("/clusters/{cluster_id}/defects/github");
    let (a, b) = tokio::join!(
        send(&app, auth("POST", &path, &token, None)),
        send(&app, auth("POST", &path, &token, None)),
    );
    let statuses = [a.0, b.0];
    assert!(
        statuses.contains(&StatusCode::CREATED) && statuses.contains(&StatusCode::CONFLICT),
        "expected one 201 and one 409, got {statuses:?} bodies={:?} {:?}",
        a.1,
        b.1
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
});

db_test!(github_error_status_mapping, |pool, dir| {
    let (gh_base, _, _, _, status, _) = mock_github().await;
    let (_state, app, token) = boot_with_github(pool.clone(), &dir, Some("ghs_bad"), gh_base).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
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

    for (gh_status, want) in [
        (StatusCode::UNAUTHORIZED, StatusCode::BAD_REQUEST),
        (StatusCode::FORBIDDEN, StatusCode::BAD_REQUEST),
        (StatusCode::NOT_FOUND, StatusCode::BAD_REQUEST),
        (StatusCode::UNPROCESSABLE_ENTITY, StatusCode::BAD_REQUEST),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ] {
        *status.lock().unwrap() = gh_status;
        sqlx::query("DELETE FROM result_defects WHERE cluster_id = $1")
            .bind(cluster_id)
            .execute(&pool)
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
        assert_eq!(st, want, "github {gh_status} -> {body}");
        let detail = body["detail"].as_str().unwrap_or("");
        assert!(!detail.contains("ghs_"), "{detail}");
        assert!(!serde_json::to_string(&body).unwrap().contains("ghs_"));
    }
});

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

db_test!(
    github_status_requires_auth_and_reports_enabled,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let (st, _) = send(
            &app,
            axum::http::Request::builder()
                .method("GET")
                .uri("/integrations/github")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        let (st, body) = send(&app, auth("GET", "/integrations/github", &token, None)).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"enabled": false}));

        let mut config = cfg(&dir, AiConfig::default());
        config.github_token = Some("ghs_x".into());
        let (_state, app2, token2) = boot_config(pool.clone(), config).await;
        let (st, body) = send(&app2, auth("GET", "/integrations/github", &token2, None)).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"enabled": true}));
    }
);

db_test!(update_project_rejects_bad_github_repo, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let key = format!("p{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"P"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    for bad in [
        r#"{"github_repo":"a/.."}"#,
        r#"{"github_repo":"https://github.com/a/b"}"#,
        r#"{"github_repo":"a/b space"}"#,
        r#"{"github_repo":"a/foo.git"}"#,
    ] {
        let (st, body) = send(
            &app,
            auth("PUT", &format!("/projects/{pid}"), &token, Some(bad)),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad} -> {body}");
    }
});

db_test!(
    update_project_normalizes_clears_and_omits_github_repo,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let key = format!("p{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, project) = send(
            &app,
            auth(
                "POST",
                "/projects",
                &token,
                Some(&format!(r#"{{"key":"{key}","name":"P"}}"#)),
            ),
        )
        .await;
        let pid = project["id"].as_str().unwrap();
        let pid_uuid = Uuid::parse_str(pid).unwrap();

        let (st, body) = send(
            &app,
            auth(
                "PUT",
                &format!("/projects/{pid}"),
                &token,
                Some(r#"{"github_repo":" acme/widget "}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body["github_repo"], "acme/widget");
        let stored: String = sqlx::query_scalar("SELECT github_repo FROM projects WHERE id = $1")
            .bind(pid_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, "acme/widget");

        let (st, body) = send(
            &app,
            auth(
                "PUT",
                &format!("/projects/{pid}"),
                &token,
                Some(r#"{"name":"P2"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "P2");
        assert_eq!(body["github_repo"], "acme/widget");
        let stored: String = sqlx::query_scalar("SELECT github_repo FROM projects WHERE id = $1")
            .bind(pid_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, "acme/widget");

        let (st, body) = send(
            &app,
            auth(
                "PUT",
                &format!("/projects/{pid}"),
                &token,
                Some(r#"{"github_repo":""}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(body["github_repo"], "");
        let stored: String = sqlx::query_scalar("SELECT github_repo FROM projects WHERE id = $1")
            .bind(pid_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, "");
    }
);

db_test!(github_issue_requires_project_github_repo, |pool, dir| {
    let (gh_base, hits, _, _, _, _) = mock_github().await;
    let (_state, app, token) =
        boot_with_github(pool.clone(), &dir, Some("ghs_test_token"), gh_base).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    // Default github_repo is '' — no project-level repo configured.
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
            .contains("github_repo"),
        "{body}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
});

db_test!(webhook_format_persists_and_update_preserves, |pool, dir| {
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
    let wid = created["id"].as_str().unwrap();

    let (st, updated) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/slack2","is_active":true}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{updated}");
    let (st, list) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/webhooks"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["format"], "slack");
    assert_eq!(list["items"][0]["url"], "https://hooks.example.com/slack2");
    assert_eq!(list["items"][0]["events"], json!(["run.triaged"]));

    let wid_uuid = Uuid::parse_str(wid).unwrap();
    let secret_after_omit: String = sqlx::query_scalar("SELECT secret FROM webhooks WHERE id = $1")
        .bind(wid_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(secret_after_omit, "s3cret");

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/discord","format":"discord","is_active":true}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, list) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/webhooks"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["format"], "discord");
    assert_eq!(list["items"][0]["events"], json!(["run.triaged"]));
    let secret_after_format: String =
        sqlx::query_scalar("SELECT secret FROM webhooks WHERE id = $1")
            .bind(wid_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(secret_after_format, "s3cret");

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/discord2","secret":"kept-unless-set","is_active":true}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, list) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/webhooks"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["format"], "discord");
    assert_eq!(list["items"][0]["events"], json!(["run.triaged"]));

    let (st, j) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/json","secret":"json-secret","events":["run.updated"]}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{j}");
    assert_eq!(j["format"], "json");
});

db_test!(update_webhook_omitted_fields_preserve_db, |pool, dir| {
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
    let (st, created) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/a","secret":"original-secret","events":["run.triaged","run.updated"],"format":"slack","is_active":true}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let wid = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/b"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    #[derive(sqlx::FromRow)]
    struct HookRow {
        secret: String,
        events: Vec<String>,
        format: String,
        url: String,
        is_active: bool,
    }
    let row: HookRow =
        sqlx::query_as("SELECT secret, events, format, url, is_active FROM webhooks WHERE id = $1")
            .bind(wid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row.url, "https://hooks.example.com/b");
    assert_eq!(row.secret, "original-secret");
    assert_eq!(
        row.events,
        vec!["run.triaged".to_string(), "run.updated".to_string()]
    );
    assert_eq!(row.format, "slack");
    assert!(row.is_active);

    // Explicit secret + events updates must persist (including empty = all events).
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/b","secret":"rotated-secret","events":["run.updated"]}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let row: HookRow =
        sqlx::query_as("SELECT secret, events, format, url, is_active FROM webhooks WHERE id = $1")
            .bind(wid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row.secret, "rotated-secret");
    assert_eq!(row.events, vec!["run.updated".to_string()]);
    assert_eq!(row.format, "slack");

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/b","events":[]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let events: Vec<String> = sqlx::query_scalar("SELECT events FROM webhooks WHERE id = $1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(events, Vec::<String>::new());
    let secret: String = sqlx::query_scalar("SELECT secret FROM webhooks WHERE id = $1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(secret, "rotated-secret");
});

db_test!(update_webhook_is_active_optional_preserves, |pool, dir| {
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
    let (st, created) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            &token,
            Some(
                r#"{"url":"https://hooks.example.com/a","secret":"s","events":["run.triaged"],"format":"json","is_active":true}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let wid = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/a","is_active":false}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let active: bool = sqlx::query_scalar("SELECT is_active FROM webhooks WHERE id = $1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!active);

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/b"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let active: bool = sqlx::query_scalar("SELECT is_active FROM webhooks WHERE id = $1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!active, "omitting is_active must not re-activate");

    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/webhooks/{wid}"),
            &token,
            Some(r#"{"url":"https://hooks.example.com/b","is_active":true}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let active: bool = sqlx::query_scalar("SELECT is_active FROM webhooks WHERE id = $1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(active);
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
    let p = &body["payload"];
    assert_eq!(p["run_id"], json!(run));
    assert!(p["cluster_count"].as_i64().unwrap() >= 1);
    assert_eq!(p["new_signature_count"].as_i64().unwrap(), 1);
    assert!(p["by_status"].get("failed").is_some());
    assert_eq!(
        p["run_url"],
        json!(format!("http://suitrun.test/runs/{run}/triage"))
    );
});

db_test!(run_triaged_zero_clusters_and_prior_only, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    // Zero-failure closed run → triage creates no clusters.
    let key = format!("z{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"Z"}}"#)),
        ),
    )
    .await;
    let pid = Uuid::parse_str(project["id"].as_str().unwrap()).unwrap();
    let (_, run_body) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"clean","include_all":true}"#),
        ),
    )
    .await;
    let run = Uuid::parse_str(run_body["id"].as_str().unwrap()).unwrap();
    send(
        &app,
        auth(
            "PUT",
            &format!("/runs/{run}"),
            &token,
            Some(r#"{"status":"closed"}"#),
        ),
    )
    .await;
    sqlx::query(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, format, is_active)
        VALUES ($1, 'https://hooks.example.com/z', 's', ARRAY['run.triaged'], 'json', TRUE)
        "#,
    )
    .bind(pid)
    .execute(&pool)
    .await
    .unwrap();
    jobs::enqueue_triage(&pool, run).await.unwrap();
    let clients = WorkerClients::for_tests(state::http_client(), dir.clone());
    assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 1);
    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM job_queue WHERE kind = 'webhook_delivery' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload["body"]["payload"]["cluster_count"], 0);
    assert_eq!(payload["body"]["payload"]["new_signature_count"], 0);

    // Later run with same signature must not taint an older run's new_signature_count
    // when that older run is re-enqueued.
    let failed = seed_failed_run(&app, &token).await;
    let failed_project: Uuid = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
        .bind(failed)
        .fetch_one(&pool)
        .await
        .unwrap();
    triage::triage_run(&pool, failed).await.unwrap();
    let sig: String = sqlx::query_scalar("SELECT signature FROM result_clusters WHERE run_id = $1")
        .bind(failed)
        .fetch_one(&pool)
        .await
        .unwrap();
    // Create an older run row with the same signature already clustered "before".
    let older: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO runs (project_id, name, status, created_at)
        VALUES ($1, 'older', 'closed', now() - interval '1 day')
        RETURNING id
        "#,
    )
    .bind(failed_project)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO result_clusters (run_id, project_id, signature, representative_text, size, flake_stats)
        VALUES ($1, $2, $3, 'old', 1, '{}'::jsonb)
        "#,
    )
    .bind(older)
    .bind(failed_project)
    .bind(&sig)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query("DELETE FROM webhook_deliveries")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM job_queue")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, format, is_active)
        SELECT $1, 'https://hooks.example.com/o', 's', ARRAY['run.triaged'], 'json', TRUE
        WHERE NOT EXISTS (SELECT 1 FROM webhooks WHERE project_id = $1 AND url LIKE '%/o')
        "#,
    )
    .bind(failed_project)
    .execute(&pool)
    .await
    .unwrap();

    let n = crate::webhooks::enqueue_run_triaged(&pool, Some("http://suitrun.test"), older)
        .await
        .unwrap();
    assert!(n >= 1);
    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM job_queue WHERE kind = 'webhook_delivery' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // Older run's signature is new relative to prior runs (none before it).
    assert_eq!(payload["body"]["payload"]["new_signature_count"], 1);

    let n = crate::webhooks::enqueue_run_triaged(&pool, Some("http://suitrun.test"), failed)
        .await
        .unwrap();
    assert!(n >= 1);
    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM job_queue WHERE kind = 'webhook_delivery' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // Later run sees the older signature → not new.
    assert_eq!(payload["body"]["payload"]["new_signature_count"], 0);
});
