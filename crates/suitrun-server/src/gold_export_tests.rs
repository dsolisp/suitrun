//! Gold.jsonl export (issue #114).

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::gold;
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

        let missing = Uuid::new_v4();
        let (st, missing_body) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{missing}/triage/gold.jsonl"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{missing_body}");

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

        let (_, tests) = send(
            &app,
            auth("GET", &format!("/runs/{run_id}/tests"), &token, None),
        )
        .await;
        let test_id = tests["items"][0]["id"].as_str().unwrap();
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
                            "message": "Expected 200 got 500",
                            "stack": "at LoginPage.ts:1"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        triage::triage_run(&pool, run_id).await.unwrap();

        let human_cluster: Uuid = sqlx::query_scalar(
            "SELECT id FROM result_clusters WHERE run_id = $1 ORDER BY id LIMIT 1",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"
        UPDATE results SET raw_failure = $2::jsonb
        WHERE id = (
          SELECT m.result_id FROM result_cluster_members m
          WHERE m.cluster_id = $1 ORDER BY m.result_id LIMIT 1
        )
        "#,
        )
        .bind(human_cluster)
        .bind(json!({
            "type": "AssertionError",
            "message": "Authorization: Bearer db-secret-token Cookie: theme=dark; session=SECRET",
            "stack": "Set-Cookie: sid=SECRET; Path=/",
            "stdout": "TOKEN=raw-db-secret"
        }))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE result_clusters SET representative_text = $2 WHERE id = $1")
            .bind(human_cluster)
            .bind("Authorization: Bearer rep-secret TOKEN=rep")
            .execute(&pool)
            .await
            .unwrap();

        let model_only: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_clusters (run_id, project_id, signature, size, representative_text, flake_stats)
        VALUES ($1, $2, 'model-only-sig', 1, 'model only',
                '{"is_flaky_candidate":false,"pass_count":0,"fail_count":1}'::jsonb)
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

        labeling::suggest_label(&pool, human_cluster, me_id, Label::Environment, "old model")
            .await
            .unwrap();
        sqlx::query(
        r#"
        INSERT INTO cluster_labels
          (cluster_id, source, label, confidence, evidence, rationale, suggested_action, model, created_by, shadow)
        VALUES ($1, 'model', 'automation_issue', NULL, '[]'::jsonb, 'newer model', NULL, 'fixture', $2, TRUE)
        "#,
    )
    .bind(human_cluster)
    .bind(me_id)
    .execute(&pool)
    .await
    .unwrap();

        let _old_human =
            labeling::override_label(&pool, human_cluster, me_id, Label::Flaky, "first override")
                .await
                .unwrap();
        let latest_human = labeling::override_label(
            &pool,
            human_cluster,
            me_id,
            Label::ProductBug,
            "Authorization: Bearer should-strip Cookie: a=b TOKEN=nope",
        )
        .await
        .unwrap();

        let human_only: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_clusters (run_id, project_id, signature, size, representative_text, flake_stats)
        VALUES ($1, $2, 'human-only-sig', 1, 'plain failure',
                '{"is_flaky_candidate":false,"pass_count":0,"fail_count":1}'::jsonb)
        RETURNING id
        "#,
    )
    .bind(run_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .unwrap();
        let newest_human =
            labeling::override_label(&pool, human_only, me_id, Label::Flaky, "no model here")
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
        assert!(!body.contains("db-secret-token"), "{body}");
        assert!(!body.contains("should-strip"), "{body}");
        assert!(!body.contains("TOKEN=nope"), "{body}");
        assert!(!body.contains("session=SECRET"), "{body}");
        assert!(!body.contains("sid=SECRET"), "{body}");
        assert!(!body.contains("rep-secret"), "{body}");
        assert!(!body.contains("TOKEN=rep"), "{body}");
        assert!(!body.contains("raw-db-secret"), "{body}");
        assert!(body.contains("[REDACTED]"), "{body}");

        let items = gold::load_jsonl(&body).expect("parse export");
        assert_eq!(items.len(), 2, "one line per human cluster: {body}");
        let primary = items
            .iter()
            .find(|i| i.id == latest_human.to_string())
            .expect("latest human");
        assert_eq!(primary.label, Label::ProductBug);
        assert_eq!(primary.mock_label, Some(Label::AutomationIssue));
        let no_model = items
            .iter()
            .find(|i| i.cluster_key == "human-only-sig")
            .expect("human-only");
        assert!(no_model.mock_label.is_none(), "{no_model:?}");

        let path = dir.join("exported-gold.jsonl");
        std::fs::write(&path, &body).unwrap();
        let via_path = gold::load_gold_from_path(&path).expect("path gold");
        assert_eq!(via_path.len(), 2);
        assert_eq!(via_path[0].id, items[0].id);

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

        let (st, date_body) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?since=2020-01-01&limit=5"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{date_body}");
        assert_eq!(gold::load_jsonl(&date_body).unwrap().len(), 2);

        let (st, bad_since) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?since=not-a-date"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad_since}");

        let (st, bad_limit) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=0"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad_limit}");

        let (st, bad_neg) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=-3"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad_neg}");

        let (st, capped) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=99999"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{capped}");
        assert_eq!(gold::load_jsonl(&capped).unwrap().len(), 2);
        // Cap is the literal 5000 (not only the named constant).
        assert_eq!(gold::resolve_export_limit(Some("99999")).unwrap(), 5000);

        let (st, one) = send_text(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=1"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let one_items = gold::load_jsonl(&one).unwrap();
        assert_eq!(one_items.len(), 1);
        // Newest human label first (`ORDER BY created_at DESC`).
        assert_eq!(
            one_items[0].id,
            newest_human.to_string(),
            "limit=1 must return newest cluster label"
        );

        let (st, bad_abc) = send(
            &app,
            auth(
                "GET",
                &format!("/projects/{project_id}/triage/gold.jsonl?limit=abc"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad_abc}");
        assert_eq!(bad_abc["code"], "bad_request", "{bad_abc}");
        assert!(
            bad_abc["detail"].as_str().unwrap_or("").contains("limit"),
            "{bad_abc}"
        );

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
