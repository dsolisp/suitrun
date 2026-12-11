//! Shadow-mode recommend integration tests.

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::embeddings;
use crate::jobs::{self, WorkerClients};
use crate::state;
use crate::test_support::{auth, boot, mcp_post, mock_openai, seed_failed_run, send};

db_test!(recommend_ranking_recall_risk_and_mcp, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    // Hist run: one "login" case failed.
    let hist_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{hist_id}"), &token, None)).await;
    let pid = run["project_id"].as_str().unwrap();
    let (_, cases) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/cases"), &token, None),
    )
    .await;
    let login = &cases["items"][0];
    let login_id = login["id"].as_str().unwrap();
    let login_key = login["external_key"].as_str().unwrap();
    let folder = login["folder_id"].as_str().unwrap();
    // Seed title is "login"; rename so path token "auth" matches LoginPage.tsx.
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{login_id}"),
            &token,
            Some(r#"{"title":"login auth form"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, cart) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"checkout cart pay"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{cart}");
    let cart_id = cart["id"].as_str().unwrap();
    let cart_key = cart["external_key"].as_str().unwrap();

    let (st, req) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/requirements"),
            &token,
            Some(
                r#"{"external_key":"REQ-AUTH","title":"Auth login flows","description":"","parent_id":null}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{req}");
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/requirements/{}/cases", req["id"].as_str().unwrap()),
            &token,
            Some(&format!(r#"{{"case_ids":["{login_id}"]}}"#)),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Shadow run: both cases fail (login hit, cart missed).
    let (_, shadow) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"shadow","include_all":true}"#),
        ),
    )
    .await;
    let shadow_id = shadow["id"].as_str().unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{shadow_id}/tests"), &token, None),
    )
    .await;
    for t in tests["items"].as_array().unwrap() {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{}/results", t["id"].as_str().unwrap()),
                &token,
                Some(r#"{"status":"failed"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let files = json!([
        "src/auth/LoginPage.tsx",
        "src/billing/Invoice.ts",
        "README.md"
    ]);
    let body = json!({ "changed_files": files, "run_id": shadow_id });
    let (st, rec) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(&body.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{rec}");

    let items = rec["recommendations"].as_array().unwrap();
    assert_eq!(items[0]["external_key"], login_key, "{rec}");
    let reasons = items[0]["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|r| r == "path_token"), "{reasons:?}");
    assert!(
        reasons.iter().any(|r| r == "requirement_link"),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r == "failure_history"),
        "{reasons:?}"
    );
    assert!(
        !items.iter().any(|i| i["external_key"] == cart_key),
        "{rec}"
    );
    let notes = rec["risk_notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.as_str() == Some("no coverage for src/billing/**")),
        "{rec}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.as_str() == Some("no coverage for README.md")),
        "{rec}"
    );
    assert_eq!(rec["recall"]["total"], 2, "{rec}");
    assert_eq!(rec["recall"]["hit"], 1, "{rec}");
    assert_eq!(rec["recall"]["missed"][0]["case_id"], cart_id);
    assert_eq!(rec["recall"]["missed"][0]["external_key"], cart_key);

    let (st, mcp) = mcp_post(
        &app,
        &token,
        "tools/call",
        json!({
            "name": "recommend_cases_for_diff",
            "arguments": {
                "project_id": pid,
                "changed_files": files,
                "run_id": shadow_id
            }
        }),
        9,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{mcp}");
    let mcp: serde_json::Value =
        serde_json::from_str(mcp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(mcp, rec);
});

db_test!(
    recommend_ai_off_byte_identical_and_no_embed_jobs,
    |pool, dir| {
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let run_id = seed_failed_run(&app, &token).await;
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let pid = run["project_id"].as_str().unwrap();

        let body = json!({
            "changed_files": ["src/auth/LoginPage.tsx"],
            "run_id": run_id,
            "diff_summary": "ignored when AI is off"
        });
        let (st, rec) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/recommend"),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{rec}");
        let obj = rec.as_object().unwrap();
        assert!(
            !obj.contains_key("recall_token_only"),
            "AI off must omit recall_token_only: {rec}"
        );
        let reasons: Vec<&str> = rec["recommendations"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r["reasons"].as_array().unwrap())
            .filter_map(|r| r.as_str())
            .collect();
        assert!(
            !reasons.contains(&"semantic"),
            "AI off must never emit semantic: {rec}"
        );
        // Wire shape matches today's token-only response (no extra top-level keys).
        let mut keys: Vec<&str> = obj.keys().map(|k| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["recall", "recommendations", "risk_notes"],
            "{keys:?}"
        );

        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind IN ('case_embed', 'case_embed_backfill')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(jobs, 0, "AI off must not enqueue case embed jobs");
    }
);

db_test!(recommend_semantic_reason_and_recall_compare, |pool, dir| {
    let suggestion = json!({
        "label": "product_bug",
        "confidence": 0.9,
        "evidence": ["x"],
        "rationale": "x",
        "suggested_action": "file_defect"
    });
    let (base_url, _) = mock_openai(suggestion).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;
    let http = state::http_client();

    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let pid = run["project_id"].as_str().unwrap().to_string();
    let (_, cases) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/cases"), &token, None),
    )
    .await;
    let folder = cases["items"][0]["folder_id"].as_str().unwrap();

    // Title shares semantic tokens with diff_summary; path tokens do not overlap.
    let (st, sem) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"checkout payment gateway timeout"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{sem}");
    let sem_id = Uuid::parse_str(sem["id"].as_str().unwrap()).unwrap();
    let sem_key = sem["external_key"].as_str().unwrap().to_string();

    // Create enqueued case_embed; drain worker so embedding is stored.
    let mut clients = WorkerClients::for_tests(http.clone(), dir.clone());
    clients.ai = ai.clone();
    let n = jobs::run_once_for_tests(&pool, &clients).await;
    assert!(n >= 1, "expected case_embed job");
    let embedded: Option<bool> =
        sqlx::query_scalar("SELECT embedding IS NOT NULL FROM cases WHERE id = $1")
            .bind(sem_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(embedded, Some(true));

    // Clear embeddings for other cases so only the semantic case can match.
    sqlx::query("UPDATE cases SET embedding = NULL WHERE id <> $1")
        .bind(sem_id)
        .execute(&pool)
        .await
        .unwrap();

    // Shadow run: only the semantic case fails.
    let (_, shadow) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"sem-shadow","include_all":true}"#),
        ),
    )
    .await;
    let shadow_id = shadow["id"].as_str().unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{shadow_id}/tests"), &token, None),
    )
    .await;
    for t in tests["items"].as_array().unwrap() {
        let tid = t["id"].as_str().unwrap();
        let case_id = t["case_id"].as_str().unwrap();
        let status = if case_id == sem_id.to_string() {
            "failed"
        } else {
            "passed"
        };
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{tid}/results"),
                &token,
                Some(&format!(r#"{{"status":"{status}"}}"#)),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let body = json!({
        "changed_files": ["docs/readme.md", "ops/deploy.yml"],
        "diff_summary": "checkout payment gateway timeout",
        "run_id": shadow_id
    });
    let (st, rec) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(&body.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{rec}");
    let items = rec["recommendations"].as_array().unwrap();
    let hit = items
        .iter()
        .find(|i| i["external_key"] == sem_key)
        .unwrap_or_else(|| panic!("semantic case missing: {rec}"));
    let reasons = hit["reasons"].as_array().unwrap();
    assert!(
        reasons.iter().any(|r| r == "semantic"),
        "expected semantic reason: {hit}"
    );
    assert!(
        !reasons.iter().any(|r| r == "path_token"),
        "path tokens must not overlap: {hit}"
    );
    assert_eq!(rec["recall"]["hit"], 1, "{rec}");
    assert_eq!(rec["recall"]["total"], 1, "{rec}");
    assert_eq!(rec["recall_token_only"]["hit"], 0, "{rec}");
    assert_eq!(rec["recall_token_only"]["total"], 1, "{rec}");
});

db_test!(case_embed_async_and_backfill, |pool, dir| {
    let suggestion = json!({
        "label": "product_bug",
        "confidence": 0.9,
        "evidence": ["x"],
        "rationale": "x",
        "suggested_action": "file_defect"
    });
    let (base_url, _) = mock_openai(suggestion).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;
    let http = state::http_client();
    let mut clients = WorkerClients::for_tests(http.clone(), dir.clone());
    clients.ai = ai.clone();

    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let pid = Uuid::parse_str(run["project_id"].as_str().unwrap()).unwrap();
    let (_, cases) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/cases"), &token, None),
    )
    .await;
    let folder = cases["items"][0]["folder_id"].as_str().unwrap();
    let case_id = Uuid::parse_str(cases["items"][0]["id"].as_str().unwrap()).unwrap();

    // Title update enqueues without blocking the write.
    let (st, updated) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{case_id}"),
            &token,
            Some(r#"{"title":"renamed for embed"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{updated}");
    assert_eq!(updated["title"], "renamed for embed");
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(pending >= 1, "title update must enqueue case_embed");

    jobs::run_once_for_tests(&pool, &clients).await;
    let has: bool = sqlx::query_scalar("SELECT embedding IS NOT NULL FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(has, "worker must store embedding");

    // Simulate missing embeddings + backfill via recommend.
    sqlx::query("UPDATE cases SET embedding = NULL WHERE project_id = $1")
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(r#"{"changed_files":["src/x.rs"]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let backfill: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed_backfill' AND status IN ('pending','running','done')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(backfill >= 1, "recommend must enqueue backfill");
    // Drain remaining jobs (embed + backfill).
    for _ in 0..5 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            break;
        }
    }
    let filled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cases WHERE project_id = $1 AND embedding IS NOT NULL",
    )
    .bind(pid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(filled >= 1, "backfill must populate embeddings");

    // Direct embed helper still works for a newly created case without waiting on recommend.
    let (st, fresh) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"fresh embed case"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{fresh}");
    let fresh_id = Uuid::parse_str(fresh["id"].as_str().unwrap()).unwrap();
    embeddings::embed_case(&pool, &http, &ai, fresh_id).await;
    let fresh_has: bool =
        sqlx::query_scalar("SELECT embedding IS NOT NULL FROM cases WHERE id = $1")
            .bind(fresh_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(fresh_has);
});
