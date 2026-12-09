//! Acceptance tests for bulk ingest and hourly purge (#82–#84).

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::results::MAX_BULK_BODY;
use crate::purge;
use crate::quarantine;
use crate::test_support::{
    auth, auth_with, backdate, boot, count, exec, seed_run_with_cases, send, with_sqlx_count,
};
use crate::triage;

async fn bulk(
    app: &axum::Router,
    token: &str,
    run_id: Uuid,
    body: &serde_json::Value,
    idem: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let raw = serde_json::to_string(body).unwrap();
    send(
        app,
        auth_with(
            "POST",
            &format!("/runs/{run_id}/results/bulk"),
            token,
            Some(&raw),
            idem,
        ),
    )
    .await
}

async fn policy_on(pool: &sqlx::PgPool, pid: Uuid) {
    sqlx::query("UPDATE projects SET quarantine_policy_enabled = TRUE WHERE id = $1")
        .bind(pid)
        .execute(pool)
        .await
        .unwrap();
}

fn passed(key: &str) -> serde_json::Value {
    json!({"results":[{"case_external_key": key, "status":"passed"}]})
}

async fn seed_n(
    app: &axum::Router,
    token: &str,
    n: usize,
) -> crate::test_support::SeededRunFixture {
    let titles: Vec<_> = (0..n).map(|i| format!("c{i}")).collect();
    let refs: Vec<_> = titles.iter().map(String::as_str).collect();
    seed_run_with_cases(app, token, &refs).await
}

async fn seed_failed_n(app: &axum::Router, token: &str, n: usize) -> (Uuid, Vec<Uuid>) {
    let fx = seed_n(app, token, n).await;
    for c in &fx.cases {
        assert_eq!(
            send(
                app,
                auth(
                    "POST",
                    &format!("/tests/{}/results", c.test_id),
                    token,
                    Some(
                        r#"{"status":"failed","raw_failure":{"message":"x","stack":"at A.java:1"}}"#,
                    ),
                ),
            )
            .await
            .0,
            StatusCode::CREATED
        );
    }
    (fx.project_id, fx.cases.iter().map(|c| c.case_id).collect())
}

async fn webhook(pool: &sqlx::PgPool, project_id: Uuid) {
    sqlx::query(
        "INSERT INTO webhooks (project_id, url, secret, events)
         VALUES ($1, 'https://example.com/hook', 's', '{result.created}')",
    )
    .bind(project_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn measure(
    app: &axum::Router,
    token: &str,
    pool: &sqlx::PgPool,
    n: usize,
    with_webhook: bool,
) -> u64 {
    let fx = seed_n(app, token, n).await;
    if with_webhook {
        webhook(pool, fx.project_id).await;
    }
    let body = json!({"results": fx.cases.iter().map(|c| json!({
        "case_external_key": c.external_key, "status":"passed"})).collect::<Vec<_>>()});
    with_sqlx_count(|| async { bulk(app, token, fx.run_id, &body, None).await })
        .await
        .1
}

db_test!(
    note_pass_skips_results_when_no_active_quarantine,
    |pool, dir| {
        for policy in [false, true] {
            let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
            let fx = seed_run_with_cases(&app, &token, &["t"]).await;
            if policy {
                policy_on(&pool, fx.project_id).await;
            }
            exec(&pool, "ALTER TABLE results RENAME TO results_x").await;
            quarantine::note_pass_many(&pool, fx.project_id, &[fx.cases[0].case_id], Uuid::nil())
                .await
                .expect("no results scan");
            exec(&pool, "ALTER TABLE results_x RENAME TO results").await;
        }
    }
);

db_test!(bulk_body_size_limits, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    for (bytes, want) in [
        (3 * 1024 * 1024, StatusCode::OK),
        (MAX_BULK_BODY + 1, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let body = json!({"results":[{"case_external_key": fx.cases[0].external_key,
            "status":"passed", "comment": "x".repeat(bytes.saturating_sub(80))}]});
        if want == StatusCode::OK {
            assert_eq!(bulk(&app, &token, fx.run_id, &body, None).await.0, want);
            continue;
        }
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/runs/{}/results/bulk", fx.run_id))
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), want);
    }
});

db_test!(bulk_dry_run_unknown_and_policy_flags, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let (st, v) = bulk(
        &app,
        &token,
        Uuid::new_v4(),
        &json!({"dry_run": true, "results":[{"case_title":"x","status":"passed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["quarantine_policy_enabled"], false);
    assert_eq!(v["blocking_failures"], 0);

    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    policy_on(&pool, fx.project_id).await;
    let (st, dry) = bulk(
        &app,
        &token,
        fx.run_id,
        &json!({"dry_run": true, "results":[{
            "case_external_key": fx.cases[0].external_key, "status":"passed"}]}),
        Some("dry-ignored"),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{dry}");
    assert_eq!(dry["quarantine_policy_enabled"], false);
    assert_eq!(dry["blocking_failures"], 0);
    assert_eq!(dry["matched"], 1);
    assert_eq!(dry["created"], 0);
    assert_eq!(
        count(&pool, "SELECT count(*) FROM idempotency_keys").await,
        0
    );
});

db_test!(bulk_match_precedence_and_order, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["Café", "Other"]).await;
    let (st, v) = bulk(
        &app,
        &token,
        fx.run_id,
        &json!({"results":[{"case_title":"café","status":"passed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["created_results"][0]["key"], fx.cases[0].external_key);
    let (st, v) = bulk(
        &app,
        &token,
        fx.run_id,
        &json!({"results":[{
            "case_external_key": fx.cases[1].external_key,
            "case_title": "café",
            "status": "failed"}]}),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["created_results"][0]["key"], fx.cases[1].external_key);

    let fx = seed_run_with_cases(&app, &token, &["dup"]).await;
    let key = &fx.cases[0].external_key;
    assert_eq!(
        bulk(
            &app,
            &token,
            fx.run_id,
            &json!({"results":[
                {"case_external_key": key, "status":"failed", "comment":"first"},
                {"case_external_key": key, "status":"passed", "comment":"second"}]}),
            None,
        )
        .await
        .0,
        StatusCode::OK
    );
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
    assert_eq!(ordered[0].0, "first");
    assert_eq!(ordered[1].0, "second");
    assert!(ordered[0].1 < ordered[1].1);
});

db_test!(bulk_idempotency_conflict_replay_rollback, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["a", "b", "c"]).await;
    let body = json!({"results": fx.cases.iter().map(|c| json!({
        "case_external_key": c.external_key, "status": "passed"})).collect::<Vec<_>>()});
    let (st, v1) = bulk(&app, &token, fx.run_id, &body, Some("idem-1")).await;
    assert_eq!(st, StatusCode::OK, "{v1}");
    let (st, v2) = bulk(&app, &token, fx.run_id, &body, Some("idem-1")).await;
    assert_eq!((st, &v1), (StatusCode::OK, &v2));
    assert_eq!(count(&pool, "SELECT count(*) FROM results").await, 3);
    assert_eq!(
        bulk(
            &app,
            &token,
            Uuid::new_v4(),
            &json!({"results":[{"case_title":"x","status":"passed"}]}),
            None,
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        bulk(
            &app,
            &token,
            fx.run_id,
            &json!({"results":[{"case_external_key": fx.cases[0].external_key, "status":"failed"}]}),
            Some("idem-1"),
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let ((st1, r1), (st2, r2)) = tokio::join!(
        bulk(&app, &token, fx.run_id, &body, Some("idem-2")),
        bulk(&app, &token, fx.run_id, &body, Some("idem-2")),
    );
    assert_eq!(st1, StatusCode::OK);
    assert_eq!((st2, r1), (StatusCode::OK, r2));
    assert_eq!(count(&pool, "SELECT count(*) FROM results").await, 6);
    let before: String = sqlx::query_scalar("SELECT latest_status FROM tests WHERE id = $1")
        .bind(fx.cases[0].test_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    exec(&pool, "DELETE FROM idempotency_keys").await;
    exec(
        &pool,
        "ALTER TABLE idempotency_keys ADD CONSTRAINT idem_fail CHECK (false)",
    )
    .await;
    assert!(bulk(
        &app,
        &token,
        fx.run_id,
        &json!({"results":[{"case_external_key": fx.cases[0].external_key, "status":"failed"}]}),
        Some("idem-roll"),
    )
    .await
    .0
    .is_server_error());
    assert_eq!(count(&pool, "SELECT count(*) FROM results").await, 6);
    let after: String = sqlx::query_scalar("SELECT latest_status FROM tests WHERE id = $1")
        .bind(fx.cases[0].test_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);
});

db_test!(bulk_note_pass_failure_still_returns_200, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    exec(
        &pool,
        "ALTER TABLE result_quarantines RENAME TO result_quarantines_x",
    )
    .await;
    assert_eq!(
        bulk(
            &app,
            &token,
            fx.run_id,
            &passed(&fx.cases[0].external_key),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM results").await, 1);
    exec(
        &pool,
        "ALTER TABLE result_quarantines_x RENAME TO result_quarantines",
    )
    .await;
});

db_test!(bulk_releases_quarantine_through_path, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["q"]).await;
    policy_on(&pool, fx.project_id).await;
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO result_quarantines
         (project_id, case_id, signature, reason, owner_id, created_by, expires_at)
         VALUES ($1, $2, 'sig', 'r', $3, $3, now() + interval '7 days')",
    )
    .bind(fx.project_id)
    .bind(fx.cases[0].case_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    let path = format!("/tests/{}/results", fx.cases[0].test_id);
    for _ in 0..(quarantine::AUTO_RELEASE_PASSES - 1) {
        assert_eq!(
            send(
                &app,
                auth("POST", &path, &token, Some(r#"{"status":"passed"}"#))
            )
            .await
            .0,
            StatusCode::CREATED
        );
    }
    assert_eq!(
        bulk(
            &app,
            &token,
            fx.run_id,
            &passed(&fx.cases[0].external_key),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM result_quarantines WHERE case_id = $1 AND released_at IS NULL",
    )
    .bind(fx.cases[0].case_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active, 0);
});

db_test!(bulk_result_created_webhooks, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_n(&app, &token, 3).await;
    webhook(&pool, fx.project_id).await;
    let body = json!({"results": fx.cases.iter().map(|c| json!({
        "case_external_key": c.external_key, "status":"passed"})).collect::<Vec<_>>()});
    let (st, v) = bulk(&app, &token, fx.run_id, &body, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM webhook_deliveries WHERE event = 'result.created'"
        )
        .await,
        3
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM webhook_deliveries WHERE status = 'pending'"
        )
        .await,
        3
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM job_queue j
             JOIN webhook_deliveries d
               ON (j.payload->>'delivery_id')::uuid = d.id
              AND (j.payload->>'webhook_id')::uuid = d.webhook_id
             WHERE j.kind = 'webhook_delivery'"
        )
        .await,
        3
    );
    let created = &v["created_results"][0];
    let result_id = created["result_id"].as_str().unwrap();
    let key = created["key"].as_str().unwrap();
    let case = fx
        .cases
        .iter()
        .find(|c| c.external_key == key)
        .expect("created result maps to seeded case");
    let jobs: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT payload FROM job_queue WHERE kind = 'webhook_delivery'")
            .fetch_all(&pool)
            .await
            .unwrap();
    let match_job = jobs
        .iter()
        .find(|p| p["body"]["payload"]["result_id"].as_str() == Some(result_id))
        .expect("delivery job for first result");
    assert_eq!(
        match_job["body"]["payload"],
        json!({
            "test_id": case.test_id,
            "result_id": created["result_id"],
            "status": "passed",
            "run_id": fx.run_id,
        })
    );

    let fx = seed_n(&app, &token, 3).await;
    webhook(&pool, fx.project_id).await;
    webhook(&pool, fx.project_id).await;
    let body = json!({"results": fx.cases.iter().map(|c| json!({
        "case_external_key": c.external_key, "status":"passed"})).collect::<Vec<_>>()});
    assert_eq!(
        bulk(&app, &token, fx.run_id, &body, None).await.0,
        StatusCode::OK
    );
    let deliveries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries d
         JOIN webhooks w ON w.id = d.webhook_id
         WHERE w.project_id = $1 AND d.event = 'result.created'",
    )
    .bind(fx.project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let jobs_n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue j
         JOIN webhook_deliveries d
           ON (j.payload->>'delivery_id')::uuid = d.id
          AND (j.payload->>'webhook_id')::uuid = d.webhook_id
         JOIN webhooks w ON w.id = d.webhook_id
         WHERE j.kind = 'webhook_delivery' AND w.project_id = $1",
    )
    .bind(fx.project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((deliveries, jobs_n), (6, 6));
});

db_test!(
    bulk_statement_count_independent_of_item_count,
    |pool, dir| {
        let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
        let a = measure(&app, &token, &pool, 10, false).await;
        let b = measure(&app, &token, &pool, 50, false).await;
        assert!(a >= 1, "expected statements, got {a}");
        assert_eq!(a, b, "bulk SQL must not scale with items ({a} vs {b})");
    }
);

db_test!(
    bulk_webhook_statement_count_independent_of_item_count,
    |pool, dir| {
        let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
        let a = measure(&app, &token, &pool, 3, true).await;
        let b = measure(&app, &token, &pool, 30, true).await;
        assert!(a >= 1, "expected statements, got {a}");
        assert_eq!(
            a, b,
            "webhook bulk SQL must not scale with items ({a} vs {b})"
        );
    }
);

db_test!(triage_flake_history_is_one_query, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let (p2, ids2) = seed_failed_n(&app, &token, 2).await;
    let (p8, ids8) = seed_failed_n(&app, &token, 8).await;
    let now = chrono::Utc::now();
    let d2 = with_sqlx_count(|| async {
        triage::flake_for_cases(&pool, p2, &ids2, now)
            .await
            .unwrap()
    })
    .await
    .1;
    let d8 = with_sqlx_count(|| async {
        triage::flake_for_cases(&pool, p8, &ids8, now)
            .await
            .unwrap()
    })
    .await
    .1;
    assert_eq!(d2, 1, "flake history must be one statement, got {d2}");
    assert_eq!(d2, d8);
});

db_test!(purge_expired_rows_and_orphan_files, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["t"]).await;
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, expires_at) VALUES
         ($1, 'expired-hash', now() - interval '1 hour'),
         ($1, 'fresh-hash', now() + interval '1 hour')",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO idempotency_keys (key, user_id, route, body_hash, response, created_at) VALUES
         ('old', $1, 'POST /x', 'h', '{}'::jsonb, now() - interval '25 hours'),
         ('fresh', $1, 'POST /y', 'h', '{}'::jsonb, now())",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    let webhook_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhooks (project_id, url, secret, events)
         VALUES ($1, 'https://example.com', 's', '{purge.only}') RETURNING id",
    )
    .bind(fx.project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    exec(&pool, "DELETE FROM webhook_deliveries").await;
    sqlx::query(
        "INSERT INTO webhook_deliveries (webhook_id, event, status, updated_at) VALUES
         ($1, 'e', 'delivered', now() - interval '25 hours'),
         ($1, 'e', 'failed', now() - interval '25 hours'),
         ($1, 'e', 'pending', now() - interval '25 hours')",
    )
    .bind(webhook_id)
    .execute(&pool)
    .await
    .unwrap();
    let grace = purge::ORPHAN_GRACE + Duration::from_secs(60);
    let orphan = dir.join(format!("{}/orphan.bin", fx.project_id));
    tokio::fs::create_dir_all(orphan.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&orphan, b"orphan").await.unwrap();
    backdate(&orphan, grace);
    let fresh = dir.join(format!("{}/fresh-orphan.bin", fx.project_id));
    tokio::fs::write(&fresh, b"fresh").await.unwrap();
    let kept_key = format!("{}/kept.bin", fx.project_id);
    let kept = dir.join(&kept_key);
    tokio::fs::write(&kept, b"kept").await.unwrap();
    backdate(&kept, grace);
    sqlx::query(
        "INSERT INTO attachments
         (owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key)
         VALUES ('case', $1, $1, 'kept.bin', 'text/plain', 4, 'abc', $2)",
    )
    .bind(fx.project_id)
    .bind(&kept_key)
    .execute(&pool)
    .await
    .unwrap();
    let (st, res) = send(
        &app,
        auth(
            "POST",
            &format!("/tests/{}/results", fx.cases[0].test_id),
            &token,
            Some(r#"{"status":"failed"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{res}");
    let result_id = Uuid::parse_str(res["id"].as_str().unwrap()).unwrap();
    let art_key = format!("{}/artifact.bin", fx.project_id);
    let art = dir.join(&art_key);
    tokio::fs::write(&art, b"art").await.unwrap();
    backdate(&art, grace);
    sqlx::query(
        "INSERT INTO result_artifacts
         (result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key)
         VALUES ($1, $2, 'log', 'artifact.bin', 'text/plain', 3, 'def', $3)",
    )
    .bind(result_id)
    .bind(fx.project_id)
    .bind(&art_key)
    .execute(&pool)
    .await
    .unwrap();
    exec(&pool, "DELETE FROM job_queue").await;
    exec(
        &pool,
        "INSERT INTO job_queue (kind, payload, status, created_at) VALUES
         ('triage', '{}'::jsonb, 'done', now() - interval '25 hours'),
         ('triage', '{}'::jsonb, 'failed', now() - interval '25 hours'),
         ('triage', '{}'::jsonb, 'pending', now() - interval '25 hours'),
         ('triage', '{}'::jsonb, 'running', now() - interval '25 hours')",
    )
    .await;
    let stats = purge::run_purge(&pool, &dir).await.unwrap();
    assert_eq!(
        (
            stats.sessions,
            stats.idempotency_keys,
            stats.jobs,
            stats.webhook_deliveries,
            stats.orphan_files
        ),
        (1, 1, 2, 2, 1)
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM sessions WHERE token_hash = 'fresh-hash'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM idempotency_keys WHERE key = 'fresh'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM job_queue WHERE status = 'pending'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM job_queue WHERE status = 'running'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM webhook_deliveries WHERE status = 'pending'"
        )
        .await,
        1
    );
    assert!(!orphan.exists() && fresh.exists() && kept.exists() && art.exists());
});

db_test!(delete_project_removes_attachment_dir, |pool, dir| {
    let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let fx = seed_run_with_cases(&app, &token, &["del"]).await;
    let attach_dir = dir.join(fx.project_id.to_string());
    tokio::fs::create_dir_all(&attach_dir).await.unwrap();
    tokio::fs::write(attach_dir.join("file.bin"), b"x")
        .await
        .unwrap();
    assert_eq!(
        send(
            &app,
            auth(
                "DELETE",
                &format!("/projects/{}", fx.project_id),
                &token,
                None
            ),
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(!attach_dir.exists());
});
