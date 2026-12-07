//! Integration tests for pgvector similar-failure search (issue #64).

use axum::http::StatusCode;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AiConfig;
use crate::embeddings;
use crate::labeling::LabelSuggestion;
use crate::state;
use crate::test_support::{auth, boot, mock_openai, seed_failed_run, send};
use crate::triage;

db_test!(similar_embeddings_ai_on_and_off, |pool, dir| {
    let http = state::http_client();
    let suggestion = LabelSuggestion {
        label: crate::labeling::Label::ProductBug,
        confidence: 0.9,
        evidence: vec!["Expected 200 got 500".into()],
        rationale: "status".into(),
        suggested_action: crate::labeling::SuggestedAction::FileDefect,
    };
    let (base_url, _) = mock_openai(serde_json::to_value(&suggestion).unwrap()).await;
    let ai = AiConfig {
        enabled: true,
        base_url: base_url.clone(),
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;

    // Two runs in the same project with near-identical failures → similar hits.
    let run_a = seed_failed_run(&app, &token).await;
    let (_, run_json) = send(&app, auth("GET", &format!("/runs/{run_a}"), &token, None)).await;
    let project_id = run_json["project_id"].as_str().unwrap().to_string();

    // Second failure via same project (seed_failed_run makes a new project each time).
    // Re-seed inside project_id:
    let (_, folders) = send(
        &app,
        auth(
            "GET",
            &format!("/projects/{project_id}/folders"),
            &token,
            None,
        ),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{project_id}/cases"),
            &token,
            Some(&format!(r#"{{"folder_id":"{folder}","title":"login-b"}}"#)),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, run_b_json) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{project_id}/runs"),
            &token,
            Some(r#"{"name":"n2","include_all":true}"#),
        ),
    )
    .await;
    let run_b = run_b_json["id"].as_str().unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{run_b}/tests"), &token, None),
    )
    .await;
    // Fail every test with a slightly different message so signatures differ.
    for t in tests["items"].as_array().unwrap() {
        let tid = t["id"].as_str().unwrap();
        let body = json!({
            "status": "failed",
            "raw_failure": {
                "type": "AssertionError",
                "message": "Expected 200 got 500 on submit",
                "stack": "at LoginPage.submit(LoginPage.ts:43)"
            }
        });
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{tid}/results"),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    triage::triage_run(&pool, run_a).await.unwrap();
    embeddings::embed_run(&pool, &http, &ai, run_a).await;
    let run_b_id = Uuid::parse_str(run_b).unwrap();
    triage::triage_run(&pool, run_b_id).await.unwrap();
    embeddings::embed_run(&pool, &http, &ai, run_b_id).await;

    let embedded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM result_clusters WHERE project_id = $1 AND embedding IS NOT NULL",
    )
    .bind(Uuid::parse_str(&project_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(embedded >= 2, "expected embeddings stored, got {embedded}");

    let cluster_a: Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_a)
            .fetch_one(&pool)
            .await
            .unwrap();

    let (st, similar) = send(
        &app,
        auth(
            "GET",
            &format!("/clusters/{cluster_a}/similar?limit=10"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{similar}");
    assert_eq!(similar["disabled"], false);
    let items = similar["items"].as_array().expect("items");
    assert!(
        !items.is_empty(),
        "expected at least one similar cluster: {similar}"
    );
    assert_eq!(items[0]["run_id"], run_b);

    // AI off → disabled flag. No new embeddings are written while off; when AI
    // was never enabled the items list stays empty (see bare cluster below).
    let (_state_off, app_off, token_off) = boot(
        pool.clone(),
        &dir,
        AiConfig {
            enabled: false,
            ..AiConfig::default()
        },
    )
    .await;
    let (st, off) = send(
        &app_off,
        auth(
            "GET",
            &format!("/clusters/{cluster_a}/similar"),
            &token_off,
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{off}");
    assert_eq!(off["disabled"], true);

    let run_bare = seed_failed_run(&app_off, &token_off).await;
    triage::triage_run(&pool, run_bare).await.unwrap();
    let cluster_bare: Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_bare)
            .fetch_one(&pool)
            .await
            .unwrap();
    let (st, bare) = send(
        &app_off,
        auth(
            "GET",
            &format!("/clusters/{cluster_bare}/similar"),
            &token_off,
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{bare}");
    assert_eq!(bare["disabled"], true);
    assert_eq!(bare["items"], json!([]));

    // MCP tool
    let (st, mcp) = crate::test_support::mcp_post(
        &app,
        &token,
        "tools/call",
        json!({
            "name": "similar_failures",
            "arguments": { "cluster_id": cluster_a, "limit": 5 }
        }),
        9,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{mcp}");
    let text = mcp["result"]["content"][0]["text"].as_str().unwrap();
    let page: Value = serde_json::from_str(text).unwrap();
    assert_eq!(page["disabled"], false);
    assert!(!page["items"].as_array().unwrap().is_empty());
});
