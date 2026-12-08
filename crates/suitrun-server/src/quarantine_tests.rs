//! Quarantine policy integration tests (issue #67).

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::test_support::{auth, boot, seed_failed_run, send};
use crate::triage;

/// Same raw_failure shape as `seed_failed_run` (clustering signature source).
fn seed_raw_failure() -> serde_json::Value {
    json!({
        "type": "AssertionError",
        "message": "Expected 200 got 500",
        "stack": "at LoginPage.submit(LoginPage.ts:42)"
    })
}

db_test!(
    quarantine_policy_off_keeps_failed_and_strict_fields,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let run_id = seed_failed_run(&app, &token).await;
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let project_id = run["project_id"].as_str().unwrap();

        let (st, project) = send(
            &app,
            auth("GET", &format!("/projects/{project_id}"), &token, None),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{project}");
        assert_eq!(project["quarantine_policy_enabled"], false);

        let (st, bulk) = send(
            &app,
            auth(
                "POST",
                &format!("/runs/{run_id}/results/bulk"),
                &token,
                Some(
                    &json!({
                        "dry_run": true,
                        "match": "external_key_then_title",
                        "results": [{"case_title": "login", "status": "failed"}]
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{bulk}");
        assert_eq!(bulk["quarantine_policy_enabled"], false);
        assert_eq!(bulk["blocking_failures"], 0);
    }
);

db_test!(
    quarantine_policy_on_exit_codes_signature_expiry_release,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let run_id = seed_failed_run(&app, &token).await;
        triage::triage_run(&pool, run_id).await.unwrap();
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let project_id = run["project_id"].as_str().unwrap().to_string();
        let actor: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        let cluster_id: Uuid =
            sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let signature: String =
            sqlx::query_scalar("SELECT signature FROM result_clusters WHERE id = $1")
                .bind(cluster_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let case_id: Uuid = sqlx::query_scalar(
            r#"
        SELECT t.case_id FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        WHERE m.cluster_id = $1 LIMIT 1
        "#,
        )
        .bind(cluster_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let expires = (Utc::now() + Duration::days(7)).to_rfc3339();
        let (st, created) = send(
            &app,
            auth(
                "POST",
                &format!("/clusters/{cluster_id}/quarantine"),
                &token,
                Some(
                    &json!({
                        "reason": "known flake",
                        "expires_at": expires,
                        "owner_id": actor
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{created}");
        assert_eq!(created.as_array().unwrap().len(), 1);

        let (st, project) = send(
            &app,
            auth(
                "PUT",
                &format!("/projects/{project_id}"),
                &token,
                Some(r#"{"quarantine_policy_enabled":true}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{project}");
        assert_eq!(project["quarantine_policy_enabled"], true);

        let test_id: Uuid =
            sqlx::query_scalar("SELECT id FROM tests WHERE run_id = $1 AND case_id = $2 LIMIT 1")
                .bind(run_id)
                .bind(case_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        // Client error_signature ignored: matching uses signature_from_raw(redacted raw).
        let (st, rec) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(
                    &json!({
                        "status": "failed",
                        "error_signature": "client-supplied-not-used",
                        "raw_failure": seed_raw_failure()
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{rec}");
        assert_eq!(rec["status"], "quarantined");

        let (st, summary) = send(
            &app,
            auth(
                "GET",
                &format!("/runs/{run_id}/reports/summary"),
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{summary}");
        assert!(
            summary["by_status"]["quarantined"].as_i64().unwrap_or(0) >= 1,
            "{summary}"
        );

        // Spoofed client signature must not quarantine a different raw failure.
        let (st, spoof) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(
                    &json!({
                        "status": "failed",
                        "error_signature": signature,
                        "raw_failure": {
                            "type": "Error",
                            "message": "unrelated failure",
                            "stack": "at Spoof.fail(Spoof.ts:1)"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{spoof}");
        assert_eq!(spoof["status"], "failed");

        // New raw signature on quarantined test stays failed (blocking).
        let (st, live) = send(
            &app,
            auth(
                "POST",
                &format!("/runs/{run_id}/results/bulk"),
                &token,
                Some(
                    &json!({
                        "dry_run": false,
                        "match": "external_key_then_title",
                        "results": [{
                            "case_title": "login",
                            "status": "failed",
                            "raw_failure": {
                                "type": "Error",
                                "message": "brand new bug",
                                "stack": "at y"
                            }
                        }]
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{live}");
        assert_eq!(live["quarantine_policy_enabled"], true);
        assert!(live["blocking_failures"].as_i64().unwrap() >= 1, "{live}");

        // Expiry: past expires_at does not apply even with matching raw.
        sqlx::query("UPDATE result_quarantines SET expires_at = now() - interval '1 hour'")
            .execute(&pool)
            .await
            .unwrap();
        let (st, expired) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(
                    &json!({
                        "status": "failed",
                        "raw_failure": seed_raw_failure()
                    })
                    .to_string(),
                ),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{expired}");
        assert_eq!(expired["status"], "failed");

        sqlx::query(
            "UPDATE result_quarantines SET expires_at = now() + interval '7 days', released_at = NULL, release_reason = NULL",
        )
        .execute(&pool)
        .await
        .unwrap();
        for _ in 0..crate::quarantine::AUTO_RELEASE_PASSES {
            let (st, pass) = send(
                &app,
                auth(
                    "POST",
                    &format!("/tests/{test_id}/results"),
                    &token,
                    Some(r#"{"status":"passed"}"#),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED, "{pass}");
        }
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM result_quarantines WHERE case_id = $1 AND released_at IS NULL",
        )
        .bind(case_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 0, "auto-release after consecutive passes");

        let audits: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_events WHERE action = 'triage.quarantine.release'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(audits >= 1);
    }
);
