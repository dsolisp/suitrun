//! Shadow-mode recommend integration tests.

use std::time::Duration;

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
        // AI off even though a mock exists — zero embedding calls expected.
        let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let _ = base_url;

        let run_id = seed_failed_run(&app, &token).await;
        let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
        let pid = run["project_id"].as_str().unwrap();
        let (_, cases) = send(
            &app,
            auth("GET", &format!("/projects/{pid}/cases"), &token, None),
        )
        .await;
        let folder = cases["items"][0]["folder_id"].as_str().unwrap();
        let case_id = cases["items"][0]["id"].as_str().unwrap();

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
                Some(r#"{"title":"ai off rename"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let emb_null: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM cases WHERE project_id = $1::uuid AND embedding IS NOT NULL",
        )
        .bind(Uuid::parse_str(pid).unwrap())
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
        let _ = new_id;

        let body = json!({
            "changed_files": ["src/auth/LoginPage.tsx"],
            "run_id": run_id,
            "diff_summary": "ignored when AI is off"
        });
        let (st, rec1) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/recommend"),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{rec1}");
        let (st, rec2) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/recommend"),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{rec2}");
        let a = serde_json::to_string(&rec1).unwrap();
        let b = serde_json::to_string(&rec2).unwrap();
        assert_eq!(a, b, "AI-off recommend must be byte-stable");
        assert!(
            !a.contains("recall_token_only") && !a.contains("semantic"),
            "{a}"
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
    let before_calls = requests.lock().unwrap().len();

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

    // Running job must not block a refresh after a concurrent edit.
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
    let pending_while_running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'case_embed' AND status = 'pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending_while_running, 1,
        "edit during running must queue a new pending job"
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
    let batch = embeddings::embed_cases_backfill(&pool, &http, &ai, pid, None, 100).await;
    assert_eq!(batch.scanned, 0);
    assert_eq!(requests.lock().unwrap().len(), before);

    let _ = before_calls;
});
