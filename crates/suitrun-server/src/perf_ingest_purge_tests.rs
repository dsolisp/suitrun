//! Acceptance tests for issues #82–#84 (review round 1).

use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::results::MAX_BULK_BODY;
use crate::purge;
use crate::quarantine;
use crate::state;
use crate::test_support::{auth, boot, seed_run_with_cases, send, SeededRunFixture};
use crate::triage;

async fn bulk_post(
    app: &axum::Router,
    token: &str,
    run_id: Uuid,
    body: &serde_json::Value,
    idem: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut b = Request::builder()
        .method("POST")
        .uri(format!("/runs/{run_id}/results/bulk"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(k) = idem {
        b = b.header("idempotency-key", k);
    }
    send(
        app,
        b.body(Body::from(serde_json::to_vec(body).unwrap()))
            .unwrap(),
    )
    .await
}

fn backdate(path: &std::path::Path, age: Duration) {
    let t = SystemTime::now() - age;
    std::fs::File::open(path).unwrap().set_modified(t).unwrap();
}

db_test!(pass_with_policy_off_skips_history_scan, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    let stats =
        quarantine::note_pass_many(&pool, fx.project_id, &[fx.cases[0].case_id], Uuid::nil())
            .await
            .unwrap();
    assert_eq!(stats.active_cases, 0);
    assert_eq!(stats.history_queries, 0);
});

db_test!(pass_policy_on_no_quarantine_skips_history, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    sqlx::query("UPDATE projects SET quarantine_policy_enabled = TRUE WHERE id = $1")
        .bind(fx.project_id)
        .execute(&pool)
        .await
        .unwrap();
    let stats =
        quarantine::note_pass_many(&pool, fx.project_id, &[fx.cases[0].case_id], Uuid::nil())
            .await
            .unwrap();
    assert_eq!(stats.active_cases, 0);
    assert_eq!(stats.history_queries, 0);
});

db_test!(
    pass_policy_on_active_quarantine_still_releases,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
        let fx = seed_run_with_cases(&app, &token, &["t"]).await;
        sqlx::query("UPDATE projects SET quarantine_policy_enabled = TRUE WHERE id = $1")
            .bind(fx.project_id)
            .execute(&pool)
            .await
            .unwrap();
        let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query(
            r#"
        INSERT INTO result_quarantines (
            project_id, case_id, signature, reason, owner_id, created_by, expires_at
        )
        VALUES ($1, $2, 'sig', 'r', $3, $3, now() + interval '7 days')
        "#,
        )
        .bind(fx.project_id)
        .bind(fx.cases[0].case_id)
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();
        for _ in 0..quarantine::AUTO_RELEASE_PASSES {
            let (st, _) = send(
                &app,
                auth(
                    "POST",
                    &format!("/tests/{}/results", fx.cases[0].test_id),
                    &token,
                    Some(r#"{"status":"passed"}"#),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM result_quarantines WHERE case_id = $1 AND released_at IS NULL",
        )
        .bind(fx.cases[0].case_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 0);
    }
);

db_test!(triage_flake_history_is_one_query, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let titles: Vec<String> = (0..8).map(|i| format!("c{i}")).collect();
    let title_refs: Vec<&str> = titles.iter().map(|s| s.as_str()).collect();
    let fx = seed_run_with_cases(&app, &token, &title_refs).await;
    for c in &fx.cases {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{}/results", c.test_id),
                &token,
                Some(r#"{"status":"failed","raw_failure":{"message":"x","stack":"at A.java:1"}}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let case_ids: Vec<_> = fx.cases.iter().map(|c| c.case_id).collect();
    let batch = triage::flake_for_cases(&pool, fx.project_id, &case_ids, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(batch.by_case.len(), case_ids.len());
    assert_eq!(
        batch.history_queries, 1,
        "flake history must be one SQL round-trip regardless of case count"
    );
});

db_test!(bulk_over_limit_returns_413, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    let pad = "x".repeat(MAX_BULK_BODY);
    let body = format!(r#"{{"results":[],"pad":"{pad}"}}"#);
    assert!(body.len() > MAX_BULK_BODY);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/runs/{}/results/bulk", fx.run_id))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
});

db_test!(bulk_mid_size_body_accepted, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    // 2–8 MiB accepted: ~3 MiB of JSON padding inside a valid bulk body.
    let pad = "y".repeat(3 * 1024 * 1024);
    let body = json!({
        "results": [{
            "case_external_key": fx.cases[0].external_key,
            "status": "passed",
            "comment": pad
        }]
    });
    let raw = serde_json::to_vec(&body).unwrap();
    assert!(raw.len() > 2 * 1024 * 1024 && raw.len() < MAX_BULK_BODY);
    let (st, v) = bulk_post(&app, &token, fx.run_id, &body, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["created"], 1);
});

db_test!(bulk_match_precedence_and_non_ascii_title, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["Café", "Other"]).await;
    let cafe = &fx.cases[0];
    let other = &fx.cases[1];
    // Title match with non-ASCII case folding via to_lowercase().
    let (st, by_title) = bulk_post(
        &app,
        &token,
        fx.run_id,
        &json!({"results":[{"case_title":"café","status":"passed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{by_title}");
    assert_eq!(by_title["created"], 1);
    assert_eq!(by_title["created_results"][0]["key"], cafe.external_key);

    // Key wins over title when both are present (precedence).
    let (st, by_key) = bulk_post(
        &app,
        &token,
        fx.run_id,
        &json!({
            "results":[{
                "case_external_key": other.external_key,
                "case_title": "café",
                "status": "failed",
                "comment": "key-wins"
            }]
        }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{by_key}");
    assert_eq!(by_key["created_results"][0]["key"], other.external_key);
    let status: String = sqlx::query_scalar("SELECT latest_status FROM tests WHERE id = $1")
        .bind(other.test_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");
});

db_test!(bulk_duplicate_test_orders_latest_status, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["dup"]).await;
    let key = &fx.cases[0].external_key;
    let (st, v) = bulk_post(
        &app,
        &token,
        fx.run_id,
        &json!({
            "results":[
                {"case_external_key": key, "status":"failed", "comment":"first"},
                {"case_external_key": key, "status":"passed", "comment":"second"}
            ]
        }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["created"], 2);
    let latest: String = sqlx::query_scalar("SELECT latest_status FROM tests WHERE id = $1")
        .bind(fx.cases[0].test_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(latest, "passed");
    let ordered: Vec<(String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT comment, created_at FROM results WHERE test_id = $1 ORDER BY created_at",
    )
    .bind(fx.cases[0].test_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].0, "first");
    assert_eq!(ordered[1].0, "second");
    assert!(ordered[0].1 < ordered[1].1);
});

db_test!(bulk_set_based_and_idempotency_atomic, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let titles: Vec<String> = (0..12).map(|i| format!("case-{i}")).collect();
    let refs: Vec<&str> = titles.iter().map(|s| s.as_str()).collect();
    let fx = seed_run_with_cases(&app, &token, &refs).await;
    let results: Vec<_> = fx
        .cases
        .iter()
        .map(|c| json!({"case_external_key": c.external_key, "status": "passed"}))
        .collect();
    let body = json!({"results": results});
    let (st, first) = bulk_post(&app, &token, fx.run_id, &body, Some("bulk-atomic-1")).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["created"], 12);

    // Atomicity: every inserted result's status matches tests.latest_status for that test,
    // taking the last created_at when duplicates exist (none here).
    let mismatched: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM tests t
        WHERE t.run_id = $1 AND t.latest_status IS DISTINCT FROM (
            SELECT r.status FROM results r
            WHERE r.test_id = t.id
            ORDER BY r.created_at DESC, r.id DESC
            LIMIT 1
        )
        "#,
    )
    .bind(fx.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mismatched, 0);

    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (st, replay) = bulk_post(&app, &token, fx.run_id, &body, Some("bulk-atomic-1")).await;
    assert_eq!(st, StatusCode::OK, "{replay}");
    assert_eq!(replay, first);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);
});

db_test!(bulk_concurrent_same_idempotency_key, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["c0", "c1", "c2"]).await;
    let results: Vec<_> = fx
        .cases
        .iter()
        .map(|c| json!({"case_external_key": c.external_key, "status": "passed"}))
        .collect();
    let body = json!({"results": results});
    let a = bulk_post(&app, &token, fx.run_id, &body, Some("concurrent-1"));
    let b = bulk_post(&app, &token, fx.run_id, &body, Some("concurrent-1"));
    let ((st1, v1), (st2, v2)) = tokio::join!(a, b);
    assert_eq!(st1, StatusCode::OK, "{v1}");
    assert_eq!(st2, StatusCode::OK, "{v2}");
    assert_eq!(v1, v2);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM results WHERE test_id = ANY($1)")
        .bind(fx.cases.iter().map(|c| c.test_id).collect::<Vec<_>>())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 3, "exactly one set of results");
});

db_test!(bulk_many_passes_constant_note_pass_queries, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let titles: Vec<String> = (0..20).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = titles.iter().map(|s| s.as_str()).collect();
    let fx = seed_run_with_cases(&app, &token, &refs).await;
    let results: Vec<_> = fx
        .cases
        .iter()
        .map(|c| json!({"case_external_key": c.external_key, "status": "passed"}))
        .collect();
    let (st, v) = bulk_post(&app, &token, fx.run_id, &json!({"results": results}), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let case_ids: Vec<_> = fx.cases.iter().map(|c| c.case_id).collect();
    let stats = quarantine::note_pass_many(&pool, fx.project_id, &case_ids, Uuid::nil())
        .await
        .unwrap();
    assert_eq!(stats.history_queries, 0);
    assert_eq!(stats.active_cases, 0);
});

db_test!(bulk_dry_run_unknown_run_and_policy_flags, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let missing = Uuid::new_v4();
    let (st, v) = bulk_post(
        &app,
        &token,
        missing,
        &json!({"dry_run": true, "results":[{"case_title":"x","status":"passed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["quarantine_policy_enabled"], false);
    assert_eq!(v["blocking_failures"], 0);
    assert_eq!(v["unmatched"].as_array().unwrap().len(), 1);

    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    sqlx::query("UPDATE projects SET quarantine_policy_enabled = TRUE WHERE id = $1")
        .bind(fx.project_id)
        .execute(&pool)
        .await
        .unwrap();
    let (st, dry) = bulk_post(
        &app,
        &token,
        fx.run_id,
        &json!({"dry_run": true, "results":[{"case_external_key": fx.cases[0].external_key, "status":"passed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{dry}");
    assert_eq!(dry["quarantine_policy_enabled"], false);
    assert_eq!(dry["blocking_failures"], 0);
    assert_eq!(dry["matched"], 1);
    assert_eq!(dry["created"], 0);
});

db_test!(purge_expired_rows_and_orphan_files, |pool, dir| {
    let state = state::AppState::new(
        pool.clone(),
        crate::test_support::cfg(&dir, Default::default()),
    );
    crate::auth::bootstrap_admin(&state).await.unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();

    sqlx::query(
        r#"
        INSERT INTO sessions (user_id, token_hash, expires_at)
        VALUES ($1, 'expired-hash', now() - interval '1 hour')
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO sessions (user_id, token_hash, expires_at)
        VALUES ($1, 'fresh-hash', now() + interval '1 hour')
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO idempotency_keys (key, user_id, route, body_hash, response, created_at)
        VALUES ('old', $1, 'POST /x', 'h', '{}'::jsonb, now() - interval '25 hours'),
               ('fresh', $1, 'POST /y', 'h', '{}'::jsonb, now())
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO job_queue (kind, payload, status, created_at)
        VALUES
          ('triage', '{}'::jsonb, 'done', now() - interval '25 hours'),
          ('triage', '{}'::jsonb, 'failed', now() - interval '25 hours'),
          ('triage', '{}'::jsonb, 'pending', now() - interval '25 hours'),
          ('triage', '{}'::jsonb, 'running', now() - interval '25 hours')
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let project_id: Uuid =
        sqlx::query_scalar("INSERT INTO projects (key, name) VALUES ($1, 'purge') RETURNING id")
            .bind(format!("q{}", &Uuid::new_v4().simple().to_string()[..8]))
            .fetch_one(&pool)
            .await
            .unwrap();

    let webhook_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhooks (project_id, url, secret) VALUES ($1, 'https://example.com', 's') RETURNING id",
    )
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO webhook_deliveries (webhook_id, event, status, updated_at)
        VALUES
          ($1, 'e', 'delivered', now() - interval '25 hours'),
          ($1, 'e', 'failed', now() - interval '25 hours'),
          ($1, 'e', 'pending', now() - interval '25 hours')
        "#,
    )
    .bind(webhook_id)
    .execute(&pool)
    .await
    .unwrap();

    let orphan_key = format!("{project_id}/orphan.bin");
    let orphan_path = dir.join(&orphan_key);
    tokio::fs::create_dir_all(orphan_path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&orphan_path, b"orphan").await.unwrap();
    backdate(
        &orphan_path,
        purge::orphan_grace() + Duration::from_secs(60),
    );

    let fresh_orphan = dir.join(format!("{project_id}/fresh-orphan.bin"));
    tokio::fs::write(&fresh_orphan, b"fresh").await.unwrap();

    let kept_key = format!("{project_id}/kept.bin");
    let kept_path = dir.join(&kept_key);
    tokio::fs::write(&kept_path, b"kept").await.unwrap();
    backdate(&kept_path, purge::orphan_grace() + Duration::from_secs(60));
    sqlx::query(
        r#"
        INSERT INTO attachments (
            owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key
        )
        VALUES ('case', $1, $1, 'kept.bin', 'text/plain', 4, 'abc', $2)
        "#,
    )
    .bind(project_id)
    .bind(&kept_key)
    .execute(&pool)
    .await
    .unwrap();

    let artifact_key = format!("{project_id}/artifact.bin");
    let artifact_path = dir.join(&artifact_key);
    tokio::fs::write(&artifact_path, b"art").await.unwrap();
    backdate(
        &artifact_path,
        purge::orphan_grace() + Duration::from_secs(60),
    );
    let folder_id: Uuid = sqlx::query_scalar(
        "INSERT INTO folders (project_id, parent_id, name, position) VALUES ($1, NULL, 'Root', 0) RETURNING id",
    )
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let case_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO cases (project_id, folder_id, external_key, title, priority, case_type)
        VALUES ($1, $2, 'k', 't', 'medium', 'functional')
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(folder_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let case_version_id: Uuid = sqlx::query_scalar(
        "INSERT INTO case_versions (case_id, version) VALUES ($1, 1) RETURNING id",
    )
    .bind(case_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO runs (project_id, name, status) VALUES ($1, 'r', 'open') RETURNING id",
    )
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let test_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO tests (run_id, case_id, case_version_id, position)
        VALUES ($1, $2, $3, 0)
        RETURNING id
        "#,
    )
    .bind(run_id)
    .bind(case_id)
    .bind(case_version_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let result_id: Uuid = sqlx::query_scalar(
        "INSERT INTO results (test_id, status) VALUES ($1, 'failed') RETURNING id",
    )
    .bind(test_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key
        )
        VALUES ($1, $2, 'log', 'artifact.bin', 'text/plain', 3, 'def', $3)
        "#,
    )
    .bind(result_id)
    .bind(project_id)
    .bind(&artifact_key)
    .execute(&pool)
    .await
    .unwrap();

    let stats = purge::run_purge(&pool, &dir).await.unwrap();
    assert!(stats.sessions >= 1);
    assert!(stats.idempotency_keys >= 1);
    assert!(stats.jobs >= 2);
    assert!(stats.webhook_deliveries >= 2);

    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE token_hash = 'expired-hash'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sessions, 0);
    let fresh_sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE token_hash = 'fresh-hash'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(fresh_sessions, 1);
    let idem_old: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = 'old'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(idem_old, 0);
    let idem_fresh: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = 'fresh'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(idem_fresh, 1);
    let pending_jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE status IN ('pending', 'running')")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(pending_jobs, 2);
    let wh_pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE status = 'pending'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(wh_pending, 1);

    assert!(!orphan_path.exists(), "aged unreferenced file removed");
    assert!(fresh_orphan.exists(), "fresh orphan survives grace window");
    assert!(kept_path.exists(), "attachments row keeps file");
    assert!(artifact_path.exists(), "result_artifacts row keeps file");
});

db_test!(purge_vanished_directory_is_not_failure, |pool, dir| {
    let gone = dir.join("vanished");
    tokio::fs::create_dir_all(&gone).await.unwrap();
    tokio::fs::remove_dir_all(&gone).await.unwrap();
    // Root still exists; a vanished subdir during walk must not fail the job.
    let n = purge::clean_orphan_files(&pool, &dir).await.unwrap();
    assert_eq!(n, 0);
});

db_test!(delete_project_removes_attachment_dir, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx: SeededRunFixture = seed_run_with_cases(&app, &token, &["t"]).await;
    let attach_dir = dir.join(fx.project_id.to_string());
    tokio::fs::create_dir_all(&attach_dir).await.unwrap();
    tokio::fs::write(attach_dir.join("file.bin"), b"x")
        .await
        .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "DELETE",
            &format!("/projects/{}", fx.project_id),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!attach_dir.exists());
});
