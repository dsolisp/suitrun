//! Acceptance tests for issues #82–#84.

use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::results::MAX_BULK_BODY;
use crate::jobs::{self, WorkerClients};
use crate::purge;
use crate::query_counters;
use crate::state;
use crate::test_support::{auth, boot, send};
use crate::triage;

db_test!(pass_with_policy_off_skips_history_scan, |pool, dir| {
    query_counters::reset();
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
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
    let (_, folders) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/folders"), &token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let (_, case) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(r#"{{"folder_id":"{folder}","title":"t"}}"#)),
        ),
    )
    .await;
    assert_eq!(case["id"].as_str().is_some(), true);
    let (_, run) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = run["id"].as_str().unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{run_id}/tests"), &token, None),
    )
    .await;
    let test_id = tests["items"][0]["id"].as_str().unwrap();
    for _ in 0..5 {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(r#"{"status":"passed"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    assert_eq!(
        query_counters::PASS_HISTORY_QUERIES.load(Ordering::SeqCst),
        0,
        "policy off must not scan result history"
    );
});

db_test!(triage_flake_history_is_one_query, |pool, dir| {
    query_counters::reset();
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let key = format!("f{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"F"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, folders) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/folders"), &token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    for i in 0..8 {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/cases"),
                &token,
                Some(&format!(r#"{{"folder_id":"{folder}","title":"c{i}"}}"#)),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (_, run) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = Uuid::parse_str(run["id"].as_str().unwrap()).unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{run_id}/tests"), &token, None),
    )
    .await;
    let items = tests["items"].as_array().unwrap();
    assert!(items.len() >= 8);
    for item in items {
        let tid = item["id"].as_str().unwrap();
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{tid}/results"),
                &token,
                Some(r#"{"status":"failed","raw_failure":{"message":"x","stack":"at A.java:1"}}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    query_counters::reset();
    triage::triage_run(&pool, run_id).await.unwrap();
    assert_eq!(
        query_counters::FLAKE_HISTORY_QUERIES.load(Ordering::SeqCst),
        1,
        "flake history must be one query regardless of failure count"
    );
});

db_test!(bulk_over_limit_returns_413, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let key = format!("b{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"B"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, run) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = run["id"].as_str().unwrap();
    let pad = "x".repeat(MAX_BULK_BODY);
    let body = format!(r#"{{"results":[],"pad":"{pad}"}}"#);
    assert!(body.len() > MAX_BULK_BODY);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/runs/{run_id}/results/bulk"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
});

db_test!(bulk_set_based_insert_and_idempotency_row, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let key = format!("i{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"I"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, folders) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/folders"), &token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let mut cases = Vec::new();
    for i in 0..12 {
        let (st, case) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/cases"),
                &token,
                Some(&format!(r#"{{"folder_id":"{folder}","title":"case-{i}"}}"#)),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{case}");
        cases.push(case["external_key"].as_str().unwrap().to_string());
    }
    let (_, run) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = run["id"].as_str().unwrap();
    let results: Vec<_> = cases
        .iter()
        .map(|k| json!({"case_external_key": k, "status": "passed", "comment": "ok"}))
        .collect();
    let body = json!({"results": results});
    let (st, first) = send(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/runs/{run_id}/results/bulk"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("idempotency-key", "bulk-roundtrip-1")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["created"], 12);
    assert_eq!(first["created_results"].as_array().unwrap().len(), 12);

    let mismatched: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM tests t
        JOIN results r ON r.test_id = t.id
        WHERE t.run_id = $1 AND t.latest_status IS DISTINCT FROM r.status
        "#,
    )
    .bind(Uuid::parse_str(run_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        mismatched, 0,
        "insert and latest_status must commit together"
    );

    let idem: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = 'bulk-roundtrip-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(idem, 1, "idempotency row must be written");

    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (st, replay) = send(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/runs/{run_id}/results/bulk"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("idempotency-key", "bulk-roundtrip-1")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{replay}");
    assert_eq!(replay, first);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);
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
        INSERT INTO idempotency_keys (key, user_id, route, body_hash, response, created_at)
        VALUES ('old', $1, 'POST /x', 'h', '{}'::jsonb, now() - interval '25 hours')
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO job_queue (kind, payload, status, created_at)
        VALUES ('triage', '{}'::jsonb, 'done', now() - interval '25 hours')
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

    let orphan_key = format!("{project_id}/orphan.bin");
    let orphan_path = dir.join(&orphan_key);
    tokio::fs::create_dir_all(orphan_path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&orphan_path, b"orphan").await.unwrap();

    let kept_key = format!("{project_id}/kept.bin");
    let kept_path = dir.join(&kept_key);
    tokio::fs::write(&kept_path, b"kept").await.unwrap();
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

    jobs::enqueue_purge(&pool).await.unwrap();
    let clients = WorkerClients::for_tests(state.http.clone(), dir.clone());
    assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 1);

    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE token_hash = 'expired-hash'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sessions, 0);
    let idem: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = 'old'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(idem, 0);
    let jobs_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'triage' AND status = 'done'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(jobs_left, 0);
    assert!(!orphan_path.exists(), "unreferenced file must be removed");
    assert!(kept_path.exists(), "referenced file must stay");
});

db_test!(delete_project_removes_attachment_dir, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let key = format!("d{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"D"}}"#)),
        ),
    )
    .await;
    let pid = Uuid::parse_str(project["id"].as_str().unwrap()).unwrap();
    let attach_dir = dir.join(pid.to_string());
    tokio::fs::create_dir_all(&attach_dir).await.unwrap();
    tokio::fs::write(attach_dir.join("file.bin"), b"x")
        .await
        .unwrap();
    assert!(attach_dir.exists());

    let (st, _) = send(
        &app,
        auth("DELETE", &format!("/projects/{pid}"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !attach_dir.exists(),
        "project attachment dir must be removed"
    );

    // Orphan cleaner is a no-op when the tree is already gone.
    let removed = purge::clean_orphan_files(&pool, &dir).await.unwrap();
    assert_eq!(removed, 0);
});
