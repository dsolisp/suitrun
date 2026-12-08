use axum::http::StatusCode;
use serde_json::Value;
use uuid::Uuid;

use crate::api::runs;
use crate::config::AiConfig;
use crate::labeling::{self, Label, LabelSuggestion, SuggestedAction, PROMPT_VERSION};
use crate::state;
use crate::test_support::{auth, boot, mock_openai, seed_failed_run, send};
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
    let from_str = serde_json::from_str::<LabelSuggestion>(
        r#"{"label":"product_bug","confidence":0.5,"evidence":"Expected 200","rationale":"r","suggested_action":"file_defect"}"#,
    )
    .unwrap();
    assert_eq!(from_str.evidence, vec!["Expected 200".to_string()]);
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
    let (base_url, requests) = mock_openai(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "fixture".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;

    let run = seed_failed_run(&app, &token).await;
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

    let run1 = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run1).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run1).await;
    assert_eq!(requests.lock().unwrap().len(), 1);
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

    let run2 = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run2).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run2).await;
    assert_eq!(requests.lock().unwrap().len(), 1);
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

    let admin: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("admin@suitrun.local")
        .fetch_one(&pool)
        .await
        .unwrap();
    labeling::override_label(&pool, cluster_id, admin, Label::ProductBug, "real")
        .await
        .unwrap();
    let (_, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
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

db_test!(triage_defect_quarantine_and_detail, |pool, dir| {
    let (state, app, token) = boot(pool.clone(), &dir, Default::default()).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    let actor: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();

    let (st, defect) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/defects"),
            &token,
            Some(r#"{"url":"https://bugs.example/1","title":"login 500"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{defect}");
    assert_eq!(defect["url"], "https://bugs.example/1");

    let (st, again) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/defects"),
            &token,
            Some(r#"{"url":"https://bugs.example/2"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{again}");

    let expires = (chrono::Utc::now() + chrono::Duration::days(7)).to_rfc3339();
    let (st, q) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/quarantine"),
            &token,
            Some(
                &serde_json::json!({
                    "reason": "flake candidate",
                    "expires_at": expires,
                    "owner_id": actor
                })
                .to_string(),
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{q}");

    // Draft via shared suggest_defect (MCP path); surfaces on GET like quarantine.
    let draft = runs::suggest_defect(
        &state,
        actor,
        cluster_id,
        "https://bugs.example/draft",
        "draft login",
    )
    .await
    .unwrap();
    assert_eq!(draft.url, "https://bugs.example/draft");

    let (st, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{detail}");
    assert!(detail["members"].as_array().unwrap()[0]["external_key"]
        .as_str()
        .is_some());
    assert!(detail["members"].as_array().unwrap()[0]["raw_failure"].is_object());
    assert_eq!(detail["defect"]["url"], "https://bugs.example/1");
    assert_eq!(
        detail["defect_suggestion"]["url"],
        "https://bugs.example/draft"
    );
    assert!(
        detail["quarantines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["reason"] == "flake candidate"),
        "{detail}"
    );

    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM results r
         JOIN result_cluster_members m ON m.result_id = r.id
         WHERE m.cluster_id = $1 AND r.status = 'failed'",
    )
    .bind(cluster_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(failed >= 1, "quarantine must not clear failures");
});

db_test!(shadow_label_is_not_effective, |pool, dir| {
    let http = state::http_client();
    let suggestion = LabelSuggestion {
        label: Label::Flaky,
        confidence: 0.7,
        evidence: vec!["Expected 200 got 500".into()],
        rationale: "shadow".into(),
        suggested_action: SuggestedAction::InvestigateFlake,
    };
    let (base_url, _) = mock_openai(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "shadow-fixture".into(),
        shadow: true,
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;
    let run = seed_failed_run(&app, &token).await;
    triage::triage_run(&pool, run).await.unwrap();
    labeling::label_run(&pool, &http, &ai, run).await;

    let cluster_id: Uuid = sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    let shadow: bool = sqlx::query_scalar(
        "SELECT shadow FROM cluster_labels WHERE cluster_id = $1 AND source = 'model'",
    )
    .bind(cluster_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(shadow);

    let (_, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
    assert!(detail["cluster"]["effective_label"].is_null(), "{detail}");
    assert_eq!(detail["cluster"]["label_status"], "shadow");

    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM results r
         JOIN result_cluster_members m ON m.result_id = r.id
         WHERE m.cluster_id = $1 AND r.status = 'failed'",
    )
    .bind(cluster_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(failed >= 1, "shadow must not clear failures");

    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/override"),
            &token,
            Some(r#"{"label":"product_bug","rationale":"keep"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
    assert_eq!(detail["cluster"]["effective_label"], "product_bug");
    assert_eq!(detail["cluster"]["label_source"], "human");
});
