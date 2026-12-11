//! Gold.jsonl export (issue #114).

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::gold::{self, GOLD_PATH_ENV};
use crate::labeling::{self, Label};
use crate::test_support::{auth, boot, seed_failed_run, send, send_text};
use crate::triage;

db_test!(
    gold_export_human_only_redaction_filters_and_roundtrip,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let run_id = seed_failed_run(&app, &token).await;
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let project_id = Uuid::parse_str(run["project_id"].as_str().unwrap()).unwrap();
        let me_id: Uuid =
            sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
                .fetch_one(&pool)
                .await
                .unwrap();

        // Empty project (fresh) would be empty; this project has no human labels yet.
        let (st, empty) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(empty, "");

        // Build two clusters via triage, then label one human + one model-only.
        let (_, tests) = send(
            &app,
            auth("GET", &format!("/runs/{run_id}/tests"), &token, None),
        )
        .await;
        let test_id = tests["items"][0]["id"].as_str().unwrap();
        let secret_msg = "Authorization: Bearer super-secret-token TOKEN=shh Expected 200 got 500";
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(
                    &json!({
                        "status": "failed",
                        "raw_failure": {
                            "type": "AssertionError",
                            "message": secret_msg,
                            "stack": "at LoginPage.ts:1",
                            "stdout": "Authorization: Bearer abc.def leaked"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        triage::triage_run(&pool, run_id).await.unwrap();

        let cluster_ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 ORDER BY id")
                .bind(run_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(!cluster_ids.is_empty());
        let human_cluster = cluster_ids[0];

        // Model-only cluster: insert a second cluster + model label (no human).
        let model_only: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_clusters (run_id, project_id, signature, size, representative_text, flake_stats)
        VALUES ($1, $2, 'model-only-sig', 1, 'model only', '{"is_flaky_candidate":false,"pass_count":0,"fail_count":1}'::jsonb)
        RETURNING id
        "#,
    )
    .bind(run_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
        sqlx::query(
        r#"
        INSERT INTO cluster_labels
          (cluster_id, source, label, confidence, evidence, rationale, suggested_action, model, shadow)
        VALUES ($1, 'model', 'environment', 0.5, '[]'::jsonb, 'model guess', NULL, 'fixture', false)
        "#,
    )
    .bind(model_only)
    .execute(&pool)
    .await
    .unwrap();

        // Human + prior model on the real cluster.
        labeling::suggest_label(
            &pool,
            human_cluster,
            me_id,
            Label::AutomationIssue,
            "prior model",
        )
        .await
        .unwrap();
        let human_id = labeling::override_label(
            &pool,
            human_cluster,
            me_id,
            Label::ProductBug,
            "Authorization: Bearer should-strip override reason TOKEN=nope",
        )
        .await
        .unwrap();

        let (st, body) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=10"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert!(!body.is_empty());
        assert!(!body.contains("super-secret-token"), "{body}");
        assert!(!body.contains("should-strip"), "{body}");
        assert!(!body.contains("TOKEN=nope"), "{body}");
        assert!(body.contains("[REDACTED]"), "{body}");

        let items = gold::load_jsonl(&body).expect("parse export");
        assert_eq!(items.len(), 1, "model-only must be excluded: {body}");
        assert_eq!(items[0].id, human_id.to_string());
        assert_eq!(items[0].label, Label::ProductBug);
        assert_eq!(items[0].mock_label, Label::AutomationIssue);
        assert!(!items[0].cluster_key.is_empty());

        // Round-trip through load_jsonl + SUITRUN_GOLD_PATH.
        let path = dir.join("exported-gold.jsonl");
        std::fs::write(&path, &body).unwrap();
        std::env::set_var(GOLD_PATH_ENV, &path);
        let via_env = gold::load_gold_or_fallback("").expect("env gold");
        std::env::remove_var(GOLD_PATH_ENV);
        assert_eq!(via_env.len(), 1);
        assert_eq!(via_env[0].id, items[0].id);

        // since filter: far-future → empty; far-past → include.
        let future = (Utc::now() + Duration::days(2))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let (st, future_body) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?since={future}"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{future_body}");
        assert_eq!(future_body, "");

        let past = "2020-01-01T00:00:00Z";
        let (st, past_body) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?since={past}&limit=1"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(gold::load_jsonl(&past_body).unwrap().len(), 1);

        // Brand-new project → empty 200.
        let key = format!("ge{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (st, proj) = send(
            &app,
            auth(
                "POST",
                "/projects",
                &token,
                Some(&format!(r#"{{"key":"{key}","name":"gold empty"}}"#)),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{proj}");
        let empty_pid = proj["id"].as_str().unwrap();
        let (st, empty2) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{empty_pid}/triage/gold.jsonl"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(empty2, "");
    }
);
