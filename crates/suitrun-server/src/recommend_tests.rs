//! Shadow-mode recommend integration tests.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

use pgvector::Vector;
use sqlx::postgres::PgPoolOptions;

use crate::config::AiConfig;
use crate::embeddings;
use crate::jobs::{self, WorkerClients};
use crate::recommend::{self, nearest_case_distances};
use crate::state;
use crate::test_support::{
    auth, boot, mcp_post, mock_embedding_vector, mock_openai, seed_failed_run, send,
};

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
    recommend_ai_off_byte_identical_and_null_embedding,
    |pool, dir| {
        let suggestion = json!({
            "label": "product_bug",
            "confidence": 0.9,
            "evidence": ["x"],
            "rationale": "x",
            "suggested_action": "file_defect"
        });
        let (base_url, requests) = mock_openai(suggestion).await;
        // AI off but pointed at the mock — any stray HTTP call is caught.
        let ai_off = AiConfig {
            enabled: false,
            base_url: base_url.clone(),
            model: "fixture".into(),
            embedding_model: "nomic-embed-text".into(),
            ..AiConfig::default()
        };
        let (_state, app, token) = boot(pool.clone(), &dir, ai_off.clone()).await;
        let http = state::http_client();

        let run_id = seed_failed_run(&app, &token).await;
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let pid = run["project_id"].as_str().unwrap();
        let project_id = Uuid::parse_str(pid).unwrap();
        let (_, cases) = send(
            &app,
            auth("GET", &format!("/projects/{pid}/cases"), &token, None),
        )
        .await;
        let folder = cases["items"][0]["folder_id"].as_str().unwrap();
        let case_id = cases["items"][0]["id"].as_str().unwrap();
        let case_uuid = Uuid::parse_str(case_id).unwrap();
        let login_key = cases["items"][0]["external_key"].as_str().unwrap();

        let (st, created) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/cases"),
                &token,
                Some(&format!(
                    r#"{{"folder_id":"{folder}","title":"ai off create"}}"#
                )),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{created}");
        let new_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

        let (st, _) = send(
            &app,
            auth(
                "PUT",
                &format!("/cases/{case_id}"),
                &token,
                Some(r#"{"title":"login auth form"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/cases/{case_id}/versions"),
                &token,
                Some(r#"{"summary":"ai off version","preconditions":"","steps":[]}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let emb_null: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM cases WHERE project_id = $1 AND embedding IS NOT NULL",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(emb_null, 0, "AI off must leave embeddings NULL");
        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind IN ('case_embed', 'case_embed_backfill')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(jobs, 0);
        assert!(
            requests.lock().unwrap().is_empty(),
            "AI off must not call embedding mock"
        );

        embeddings::embed_case(&pool, &http, &ai_off, case_uuid).await;
        embeddings::embed_case(&pool, &http, &ai_off, new_id).await;
        let batch = embeddings::embed_cases_backfill(&pool, &http, &ai_off, project_id, 100).await;
        assert_eq!(batch.scanned, 0);
        assert!(
            jobs::enqueue_case_embed_backfill(&pool, &ai_off, project_id)
                .await
                .unwrap()
                .is_none()
        );
        let jobs_after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind IN ('case_embed', 'case_embed_backfill')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(jobs_after, 0, "AI-off enqueue must not insert jobs");
        assert!(
            requests.lock().unwrap().is_empty(),
            "AI-off worker helpers must be no-ops"
        );
        let still_null: bool =
            sqlx::query_scalar("SELECT embedding IS NULL FROM cases WHERE id = $1")
                .bind(case_uuid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(still_null);

        // path tokens: auth ∩ {login,auth,form} → path_hits=1 → score 11.
        // run_id excludes that run's own failures from failure_history.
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
        let expected = json!({
            "recommendations": [{
                "case_id": case_id,
                "external_key": login_key,
                "title": "login auth form",
                "score": 11,
                "reasons": ["path_token"]
            }],
            "risk_notes": [],
            "recall": {
                "hit": 1,
                "total": 1,
                "missed": []
            }
        });
        assert_eq!(
            serde_json::to_string(&rec).unwrap(),
            serde_json::to_string(&expected).unwrap(),
            "AI-off recommend must match literal JSON"
        );
        assert!(requests.lock().unwrap().is_empty());
    }
);

db_test!(recommend_semantic_recall_compare_and_edges, |pool, dir| {
    let suggestion = json!({
        "label": "product_bug",
        "confidence": 0.9,
        "evidence": ["x"],
        "rationale": "x",
        "suggested_action": "file_defect"
    });
    let (base_url, requests) = mock_openai(suggestion).await;
    let ai = AiConfig {
        enabled: true,
        base_url: base_url.clone(),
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
    let pid = run["project_id"].as_str().unwrap().to_string();
    let (_, cases) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/cases"), &token, None),
    )
    .await;
    let folder = cases["items"][0]["folder_id"].as_str().unwrap();
    let login_id = cases["items"][0]["id"].as_str().unwrap().to_string();
    // Rename login so path token "auth" matches LoginPage.tsx.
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

    // Drain embed jobs for login rename + semantic create.
    for _ in 0..10 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            break;
        }
    }
    sqlx::query("UPDATE cases SET embedding = NULL WHERE id <> $1")
        .bind(sem_id)
        .execute(&pool)
        .await
        .unwrap();

    // Historical failure for the semantic-only case (before the shadow run).
    let (_, hist) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"sem-hist","include_all":true}"#),
        ),
    )
    .await;
    let hist_id = hist["id"].as_str().unwrap();
    let (_, hist_tests) = send(
        &app,
        auth("GET", &format!("/runs/{hist_id}/tests"), &token, None),
    )
    .await;
    for t in hist_tests["items"].as_array().unwrap() {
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

    // Deep path must survive into the embedding query (not collapsed to <PATH>).
    let deep = "apps/web/src/pages/checkout/PaymentForm.tsx";
    let (st, deep_rec) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(
                &json!({
                    "changed_files": [deep],
                    "diff_summary": "checkout payment gateway"
                })
                .to_string(),
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{deep_rec}");
    let emb_reqs: Vec<_> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.get("input").is_some())
        .cloned()
        .collect();
    assert!(
        emb_reqs.iter().any(|r| {
            r["input"]
                .as_str()
                .map(|s| s.contains("checkout") && !s.contains("<PATH>"))
                .unwrap_or(false)
        }),
        "deep path must reach embed input: {emb_reqs:?}"
    );

    // Shadow run: login (token) + semantic case both fail.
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
        let status = if case_id == sem_id.to_string() || case_id == login_id {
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
        "changed_files": ["src/auth/LoginPage.tsx", "docs/readme.md"],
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
    let sem_hit = items
        .iter()
        .find(|i| i["external_key"] == sem_key)
        .unwrap_or_else(|| panic!("semantic case missing: {rec}"));
    assert!(
        sem_hit["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "semantic"),
        "{sem_hit}"
    );
    assert!(
        !sem_hit["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "path_token"),
        "{sem_hit}"
    );
    assert!(
        sem_hit["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "failure_history"),
        "semantic-only cases still get failure_history: {sem_hit}"
    );
    // recall (token+semantic) > recall_token_only > 0
    let full_hit = rec["recall"]["hit"].as_u64().unwrap();
    let token_hit = rec["recall_token_only"]["hit"].as_u64().unwrap();
    assert_eq!(rec["recall"]["total"], 2, "{rec}");
    assert!(
        full_hit > token_hit,
        "recall {full_hit} > token {token_hit}"
    );
    assert!(token_hit > 0, "token-only must hit login: {rec}");
    assert_eq!(full_hit, 2, "{rec}");

    // Semantic does not clear path risk notes for uncovered files.
    assert!(
        rec["risk_notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str() == Some("no coverage for docs/**")),
        "{rec}"
    );

    // No run_id → no recall fields.
    let (st, bare) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(r#"{"changed_files":["src/auth/LoginPage.tsx"]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{bare}");
    assert!(bare.get("recall").is_none(), "{bare}");
    assert!(bare.get("recall_token_only").is_none(), "{bare}");
});

db_test!(recommend_ai_on_embed_error_degrades, |pool, dir| {
    let ai = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:1/v1".into(),
        timeout: Duration::from_secs(1),
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai).await;
    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let pid = run["project_id"].as_str().unwrap();
    let (_, cases) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/cases"), &token, None),
    )
    .await;
    let login_id = cases["items"][0]["id"].as_str().unwrap();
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

    let (st, rec) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/recommend"),
            &token,
            Some(r#"{"changed_files":["src/auth/LoginPage.tsx"]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{rec}");
    let items = rec["recommendations"].as_array().unwrap();
    assert!(
        !items.is_empty(),
        "token ranking must survive embed outage: {rec}"
    );
    assert!(
        items.iter().all(|i| {
            !i["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r == "semantic")
        }),
        "{rec}"
    );
});

db_test!(case_embed_change_detection_and_backfill, |pool, dir| {
    let suggestion = json!({
        "label": "product_bug",
        "confidence": 0.9,
        "evidence": ["x"],
        "rationale": "x",
        "suggested_action": "file_defect"
    });
    let (base_url, requests) = mock_openai(suggestion).await;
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

    // Isolate: finish/clear any seed embed jobs before the assertions.
    for _ in 0..10 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            break;
        }
    }
    sqlx::query("DELETE FROM job_queue WHERE kind IN ('case_embed', 'case_embed_backfill')")
        .execute(&pool)
        .await
        .unwrap();

    // Identical title → no enqueue.
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{case_id}"),
            &token,
            Some(r#"{"title":"login"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 0, "identical title must not enqueue");

    // Unrelated field → no enqueue.
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{case_id}"),
            &token,
            Some(r#"{"priority":"high"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 0, "priority-only update must not enqueue");

    // Real title change → enqueue.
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
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 1, "title change must enqueue exactly one job");

    jobs::run_once_for_tests(&pool, &clients).await;
    let has: bool = sqlx::query_scalar("SELECT embedding IS NOT NULL FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(has);

    // Version with same summary → no enqueue; changed summary → enqueue.
    sqlx::query("DELETE FROM job_queue WHERE kind = 'case_embed'")
        .execute(&pool)
        .await
        .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/cases/{case_id}/versions"),
            &token,
            Some(r#"{"summary":"","preconditions":"","steps":[]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 0, "unchanged summary must not enqueue");

    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/cases/{case_id}/versions"),
            &token,
            Some(r#"{"summary":"new summary text","preconditions":"","steps":[]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 1, "changed summary must enqueue");

    // Running job: two edits while running leave exactly one pending refresh.
    sqlx::query(
        "UPDATE job_queue SET status = 'running', locked_at = now() \
         WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{case_id}"),
            &token,
            Some(r#"{"title":"edited while running"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{case_id}"),
            &token,
            Some(r#"{"title":"second edit while running"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pending_while_running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending_while_running, 1,
        "two edits during running must leave exactly one pending job"
    );

    // Backfill: clear embeddings for all cases in project, run recommend, drain.
    for _ in 0..20 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            break;
        }
    }
    let (st, extra) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"second case for backfill"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{extra}");
    sqlx::query("UPDATE cases SET embedding = NULL WHERE project_id = $1")
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    requests.lock().unwrap().clear();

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
    for _ in 0..20 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            break;
        }
    }
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    let filled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cases WHERE project_id = $1 AND embedding IS NOT NULL",
    )
    .bind(pid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(filled, total, "backfill must embed every case");

    let calls_after = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.get("input").is_some())
        .count();
    assert!(calls_after >= total as usize, "expected embed calls");

    // Second backfill → 0 new embedding HTTP calls.
    let before = requests.lock().unwrap().len();
    let batch = embeddings::embed_cases_backfill(&pool, &http, &ai, pid, 100).await;
    assert_eq!(batch.scanned, 0);
    assert_eq!(requests.lock().unwrap().len(), before);

    // Head completed + continuation running → new head enqueue is skipped (R9).
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    let head = jobs::enqueue_case_embed_backfill(&pool, &ai, pid)
        .await
        .unwrap()
        .expect("head");
    sqlx::query("UPDATE job_queue SET status = 'done', locked_at = NULL WHERE id = $1")
        .bind(head)
        .execute(&pool)
        .await
        .unwrap();
    let cont = jobs::enqueue_case_embed_backfill(&pool, &ai, pid)
        .await
        .unwrap()
        .expect("continuation");
    sqlx::query("UPDATE job_queue SET status = 'running', locked_at = now() WHERE id = $1")
        .bind(cont)
        .execute(&pool)
        .await
        .unwrap();
    let blocked = jobs::enqueue_case_embed_backfill(&pool, &ai, pid)
        .await
        .unwrap();
    assert!(
        blocked.is_none(),
        "running continuation must block a new head"
    );

    // Handler continuation across >1 batch (batch size via WorkerClients).
    clients.case_backfill_batch = 1;
    sqlx::query(
        "UPDATE cases SET embedding = NULL, embedding_failed_at = NULL WHERE project_id = $1",
    )
    .bind(pid)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    requests.lock().unwrap().clear();
    assert!(jobs::enqueue_case_embed_backfill(&pool, &ai, pid)
        .await
        .unwrap()
        .is_some());
    for _ in 0..20 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            let pending: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM job_queue \
                 WHERE kind = 'case_embed_backfill' AND status = 'pending'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if pending == 0 {
                break;
            }
        }
    }
    clients.case_backfill_batch = embeddings::CASE_BACKFILL_BATCH;
    let filled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cases WHERE project_id = $1 AND embedding IS NOT NULL",
    )
    .bind(pid)
    .fetch_one(&pool)
    .await
    .unwrap();
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(filled, total, "multi-batch backfill must embed every case");
    let passes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed_backfill' AND status = 'done'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        passes >= 2,
        "full batches must enqueue follow-up jobs: done={passes}"
    );

    // Pending base job: two edits collapse — exactly one pending, no :refresh (K2).
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    jobs::enqueue_case_embed(&pool, &ai, case_id).await.unwrap();
    jobs::enqueue_case_embed(&pool, &ai, case_id).await.unwrap();
    let pending_base: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue \
         WHERE kind = 'case_embed' AND status = 'pending' \
           AND dedupe_key = $1",
    )
    .bind(format!("case_embed:{case_id}"))
    .fetch_one(&pool)
    .await
    .unwrap();
    let refresh_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue \
         WHERE kind = 'case_embed' AND dedupe_key = $1",
    )
    .bind(format!("case_embed:{case_id}:refresh"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending_base, 1, "pending edits must collapse to one job");
    assert_eq!(refresh_rows, 0, "pending base must not create :refresh");

    // Running base + locked row: enqueue serializes via FOR UPDATE and inserts :refresh.
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    let running_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO job_queue (kind, payload, dedupe_key, status, locked_at)
        VALUES ('case_embed', $1, $2, 'running', now())
        RETURNING id
        "#,
    )
    .bind(json!({ "case_id": case_id }))
    .bind(format!("case_embed:{case_id}"))
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut hold_job = pool.begin().await.unwrap();
    let _: String = sqlx::query_scalar("SELECT status FROM job_queue WHERE id = $1 FOR UPDATE")
        .bind(running_id)
        .fetch_one(&mut *hold_job)
        .await
        .unwrap();
    let pool_r = pool.clone();
    let ai_r = ai.clone();
    let refresh_enqueue =
        tokio::spawn(async move { jobs::enqueue_case_embed(&pool_r, &ai_r, case_id).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !refresh_enqueue.is_finished(),
        "enqueue must block on FOR UPDATE of the running base job"
    );
    hold_job.commit().await.unwrap();
    refresh_enqueue.await.unwrap().unwrap();
    let refresh_ok: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue \
         WHERE kind = 'case_embed' AND dedupe_key = $1 AND status = 'pending'",
    )
    .bind(format!("case_embed:{case_id}:refresh"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refresh_ok, 1, "running base must queue :refresh after lock");

    // Backfill terminates when every embed fails (batch < case count).
    clients.case_backfill_batch = 2;
    let bad_ai_chain = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:1/v1".into(),
        timeout: Duration::from_secs(1),
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    clients.ai = bad_ai_chain.clone();
    sqlx::query(
        "UPDATE cases SET embedding = NULL, embedding_failed_at = NULL WHERE project_id = $1",
    )
    .bind(pid)
    .execute(&pool)
    .await
    .unwrap();
    // Ensure ≥3 cases so one full batch (2) leaves remainder.
    let case_n: i64 = sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(case_n >= 2, "need multiple cases for fail-chain test");
    if case_n < 3 {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/cases"),
                &token,
                Some(&format!(
                    r#"{{"folder_id":"{folder}","title":"fail-chain third"}}"#
                )),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        sqlx::query(
            "UPDATE cases SET embedding = NULL, embedding_failed_at = NULL WHERE project_id = $1",
        )
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(jobs::enqueue_case_embed_backfill(&pool, &bad_ai_chain, pid)
        .await
        .unwrap()
        .is_some());
    for _ in 0..30 {
        if jobs::run_once_for_tests(&pool, &clients).await == 0 {
            let pending: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM job_queue \
                 WHERE kind = 'case_embed_backfill' AND status = 'pending'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if pending == 0 {
                break;
            }
        }
    }
    let pending_bf: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue \
         WHERE kind = 'case_embed_backfill' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending_bf, 0, "failing backfill chain must terminate");
    let unmarked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cases \
         WHERE project_id = $1 AND embedding IS NULL AND embedding_failed_at IS NULL",
    )
    .bind(pid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        unmarked, 0,
        "every failed case must set embedding_failed_at"
    );
    clients.case_backfill_batch = embeddings::CASE_BACKFILL_BATCH;
    clients.ai = ai.clone();

    // embedding_failed_at cooldown: recent failure skipped; aged failure retried; edit clears.
    let fail_case = case_id;
    sqlx::query("UPDATE cases SET embedding = NULL, embedding_failed_at = now() WHERE id = $1")
        .bind(fail_case)
        .execute(&pool)
        .await
        .unwrap();
    let skipped = embeddings::embed_cases_backfill(&pool, &http, &ai, pid, 100).await;
    let still_null: bool = sqlx::query_scalar("SELECT embedding IS NULL FROM cases WHERE id = $1")
        .bind(fail_case)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        still_null,
        "recent failure must be skipped: scanned={}",
        skipped.scanned
    );
    sqlx::query("UPDATE cases SET embedding_failed_at = now() - interval '25 hours' WHERE id = $1")
        .bind(fail_case)
        .execute(&pool)
        .await
        .unwrap();
    let retried = embeddings::embed_cases_backfill(&pool, &http, &ai, pid, 100).await;
    assert!(retried.scanned >= 1);
    let has: bool = sqlx::query_scalar("SELECT embedding IS NOT NULL FROM cases WHERE id = $1")
        .bind(fail_case)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(has, "aged failure must be retried");
    sqlx::query("UPDATE cases SET embedding = NULL, embedding_failed_at = now() WHERE id = $1")
        .bind(fail_case)
        .execute(&pool)
        .await
        .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "PUT",
            &format!("/cases/{fail_case}"),
            &token,
            Some(r#"{"title":"clears failed_at"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cleared: bool =
        sqlx::query_scalar("SELECT embedding_failed_at IS NULL FROM cases WHERE id = $1")
            .bind(fail_case)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(cleared, "title edit clears embedding_failed_at");

    // Failing embed marks embedding_failed_at.
    let bad_ai = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:1/v1".into(),
        timeout: Duration::from_secs(1),
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    sqlx::query("UPDATE cases SET embedding = NULL, embedding_failed_at = NULL WHERE id = $1")
        .bind(fail_case)
        .execute(&pool)
        .await
        .unwrap();
    embeddings::embed_case(&pool, &http, &bad_ai, fail_case).await;
    let marked: bool =
        sqlx::query_scalar("SELECT embedding_failed_at IS NOT NULL FROM cases WHERE id = $1")
            .bind(fail_case)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(marked, "embed failure must set embedding_failed_at");
});

db_test!(semantic_hnsw_limit_with_multi_project_noise, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let me: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
        .fetch_one(&pool)
        .await
        .unwrap();

    async fn make_project(app: &axum::Router, token: &str, name: &str) -> (Uuid, Uuid) {
        let key = format!("h{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (st, proj) = send(
            app,
            auth(
                "POST",
                "/projects",
                token,
                Some(&format!(r#"{{"key":"{key}","name":"{name}"}}"#)),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{proj}");
        let pid = Uuid::parse_str(proj["id"].as_str().unwrap()).unwrap();
        let (_, folders) = send(
            app,
            auth("GET", &format!("/projects/{pid}/folders"), token, None),
        )
        .await;
        let folder = Uuid::parse_str(folders["items"][0]["id"].as_str().unwrap()).unwrap();
        (pid, folder)
    }

    let (noise_pid, noise_folder) = make_project(&app, &token, "hnsw-noise").await;
    let (target_pid, target_folder) = make_project(&app, &token, "hnsw-target").await;

    let query_vals = mock_embedding_vector("checkout payment gateway");
    let query = Vector::from(query_vals.clone());
    let far_vals = mock_embedding_vector("zzzz unrelated noise vector");

    for i in 0..120 {
        sqlx::query(
            r#"
            INSERT INTO cases (project_id, folder_id, external_key, title, created_by, embedding)
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(noise_pid)
        .bind(noise_folder)
        .bind(format!("noise-{i}"))
        .bind(format!("noise case {i}"))
        .bind(me)
        .bind(Vector::from(far_vals.clone()))
        .execute(&pool)
        .await
        .unwrap();
    }

    // 105 target vectors with distinct distances (scaled toward the query).
    let mut target_ids = Vec::new();
    for i in 0..105 {
        let mut v = query_vals.clone();
        // Larger i → more noise → farther from query.
        let scale = 1.0 - (i as f32) * 0.008;
        for (j, x) in v.iter_mut().enumerate() {
            *x = *x * scale + (j as f32 * 0.00001) * (i as f32);
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        for x in &mut v {
            *x /= norm;
        }
        let id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO cases (project_id, folder_id, external_key, title, created_by, embedding)
            VALUES ($1, $2, $3, $4, $5, $6)
            RETURNING id
            "#,
        )
        .bind(target_pid)
        .bind(target_folder)
        .bind(format!("tgt-{i}"))
        .bind(format!("target checkout {i}"))
        .bind(me)
        .bind(Vector::from(v))
        .fetch_one(&pool)
        .await
        .unwrap();
        target_ids.push(id);
    }
    let mut ranked: Vec<(Uuid, f64)> = sqlx::query_as(
        r#"
        SELECT id, (embedding <=> $1)::float8
        FROM cases WHERE project_id = $2 AND embedding IS NOT NULL
        ORDER BY embedding <=> $1
        "#,
    )
    .bind(query.clone())
    .bind(target_pid)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ranked.len(), 105);
    let farthest: Vec<Uuid> = ranked
        .split_off(100)
        .into_iter()
        .map(|(id, _)| id)
        .collect();

    // Single-connection pool so session GUCs apply inside `nearest_case_distances`.
    // Disable project btrees so the planner must use HNSW; without
    // `apply_hnsw_settings` (iterative_scan + raised ef_search), a filtered HNSW
    // scan cannot fill LIMIT 100 among multi-project noise.
    let single = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .expect("single-connection pool");
    sqlx::query("SET enable_seqscan = off")
        .execute(&single)
        .await
        .unwrap();
    sqlx::query(
        r#"
        UPDATE pg_index SET indisvalid = false
        WHERE indexrelid IN (
            'cases_project_folder_idx'::regclass,
            'cases_project_id_external_key_key'::regclass
        )
        "#,
    )
    .execute(&single)
    .await
    .unwrap();
    sqlx::query("ANALYZE cases").execute(&single).await.unwrap();

    // EXPLAIN mirrors production SQL (including project_id) and must name the HNSW index.
    let mut tx = single.begin().await.unwrap();
    recommend::apply_hnsw_settings(&mut tx).await.unwrap();
    let scan: String = sqlx::query_scalar("SHOW hnsw.iterative_scan")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(scan.trim(), "relaxed_order");
    let ef: String = sqlx::query_scalar("SHOW hnsw.ef_search")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(ef.trim(), recommend::SEMANTIC_CANDIDATE_LIMIT.to_string());
    let plan_lines: Vec<String> = sqlx::query_scalar(
        r#"
        EXPLAIN
        SELECT c.id, (c.embedding <=> $1)::float8 AS distance
        FROM cases c
        WHERE c.project_id = $2 AND c.embedding IS NOT NULL
        ORDER BY c.embedding <=> $1
        LIMIT $3
        "#,
    )
    .bind(query.clone())
    .bind(target_pid)
    .bind(recommend::SEMANTIC_CANDIDATE_LIMIT)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let plan = plan_lines.join("\n");
    assert!(
        plan.contains("cases_embedding_hnsw_idx"),
        "expected cases_embedding_hnsw_idx in plan, got: {plan}"
    );

    // Production path: only `nearest_case_distances` applies HNSW settings.
    let rows = nearest_case_distances(&single, target_pid, query)
        .await
        .expect("hnsw query");
    assert_eq!(
        rows.len(),
        100,
        "LIMIT 100 must fill under HNSW (needs iterative_scan + ef_search)"
    );
    let returned: std::collections::HashSet<Uuid> = rows.iter().map(|(id, _)| *id).collect();
    for id in &farthest {
        assert!(
            !returned.contains(id),
            "ORDER BY must exclude farthest id {id}"
        );
    }
    for (id, _) in &rows {
        assert!(target_ids.contains(id), "neighbor {id} must be target");
    }

    sqlx::query(
        r#"
        UPDATE pg_index SET indisvalid = true
        WHERE indexrelid IN (
            'cases_project_folder_idx'::regclass,
            'cases_project_id_external_key_key'::regclass
        )
        "#,
    )
    .execute(&single)
    .await
    .unwrap();
    single.close().await;
});

db_test!(case_update_for_update_skips_redundant_embed, |pool, dir| {
    // Without FOR UPDATE the handler reads the pre-commit value, sees a "change",
    // and spuriously queues case_embed — even when the peer already wrote the same text.
    let suggestion = json!({
        "label": "product_bug",
        "confidence": 0.9,
        "evidence": ["x"],
        "rationale": "x",
        "suggested_action": "file_defect"
    });
    let (base_url, _requests) = mock_openai(suggestion).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "fixture".into(),
        embedding_model: "nomic-embed-text".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai).await;
    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let (_, cases) = send(
        &app,
        auth(
            "GET",
            &format!("/projects/{}/cases", run["project_id"].as_str().unwrap()),
            &token,
            None,
        ),
    )
    .await;
    let case_id = Uuid::parse_str(cases["items"][0]["id"].as_str().unwrap()).unwrap();
    let me: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
        .fetch_one(&pool)
        .await
        .unwrap();

    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();

    // Title: peer UPDATE to 'X' (uncommitted) + PUT {"title":"X"} → 0 embed jobs.
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("UPDATE cases SET title = 'X' WHERE id = $1")
        .bind(case_id)
        .execute(&mut *hold)
        .await
        .unwrap();
    let app2 = app.clone();
    let token2 = token.clone();
    let put = tokio::spawn(async move {
        send(
            &app2,
            auth(
                "PUT",
                &format!("/cases/{case_id}"),
                &token2,
                Some(r#"{"title":"X"}"#),
            ),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!put.is_finished(), "PUT must wait on peer UPDATE row lock");
    hold.commit().await.unwrap();
    let (st, body) = put.await.unwrap();
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["title"], "X");
    let pending_title: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending_title, 0,
        "FOR UPDATE must see committed peer title — no spurious embed"
    );

    // Version: peer inserts summary 'S' + bumps current_version; POST same summary → 0 jobs.
    sqlx::query("DELETE FROM job_queue WHERE kind LIKE 'case_embed%'")
        .execute(&pool)
        .await
        .unwrap();
    let mut hold = pool.begin().await.unwrap();
    let _: String = sqlx::query_scalar("SELECT title FROM cases WHERE id = $1 FOR UPDATE")
        .bind(case_id)
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    let next: i32 = sqlx::query_scalar(
        r#"
        UPDATE cases SET current_version = current_version + 1, updated_at = now()
        WHERE id = $1 RETURNING current_version
        "#,
    )
    .bind(case_id)
    .fetch_one(&mut *hold)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO case_versions (case_id, version, summary, preconditions, created_by)
        VALUES ($1, $2, 'S', '', $3)
        "#,
    )
    .bind(case_id)
    .bind(next)
    .bind(me)
    .execute(&mut *hold)
    .await
    .unwrap();
    let app3 = app.clone();
    let token3 = token.clone();
    let post = tokio::spawn(async move {
        send(
            &app3,
            auth(
                "POST",
                &format!("/cases/{case_id}/versions"),
                &token3,
                Some(r#"{"summary":"S","preconditions":"","steps":[]}"#),
            ),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !post.is_finished(),
        "version POST must wait on peer case row lock"
    );
    hold.commit().await.unwrap();
    let (st, body) = post.await.unwrap();
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let pending_ver: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending_ver, 0,
        "FOR UPDATE must see committed peer summary — no spurious embed"
    );
});
