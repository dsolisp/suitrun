//! MCP Streamable HTTP tests (discover, tools, scopes).

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::config::AiConfig;
use crate::test_support::{auth, boot, mcp_post, mcp_post_raw, seed_failed_run, send};
use crate::triage;

async fn mint_scoped_token(app: &axum::Router, session: &str, scopes: &[&str]) -> String {
    let body = json!({ "name": "mcp-test", "scopes": scopes });
    let (st, resp) = send(
        app,
        auth("POST", "/auth/tokens", session, Some(&body.to_string())),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{resp}");
    resp["token"].as_str().unwrap().to_string()
}

db_test!(mcp_discover_tools_authz_and_find_cases, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;

    let (st, discover) = mcp_post(&app, &token, "server/discover", json!({}), 1).await;
    assert_eq!(st, StatusCode::OK, "{discover}");
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!(["2026-07-28"]),
        "{discover}"
    );

    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let pid = run["project_id"].as_str().unwrap();

    let (st, listed) = mcp_post(&app, &token, "tools/list", json!({}), 2).await;
    assert_eq!(st, StatusCode::OK, "{listed}");
    let mut names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "find_cases",
            "flaky_tests",
            "get_requirement_coverage",
            "get_run",
            "list_clusters",
            "list_projects",
            "list_runs",
            "recommend_cases_for_diff",
            "report_results",
            "similar_failures",
            "suggest_cluster_defect",
            "suggest_cluster_label",
            "suggest_cluster_quarantine",
            "triage_run",
        ]
    );

    let (st, found) = mcp_post(
        &app,
        &token,
        "tools/call",
        json!({
            "name": "find_cases",
            "arguments": { "project_id": pid, "q": "login", "limit": 10 }
        }),
        3,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{found}");
    let text = found["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    let page: Value = serde_json::from_str(text).unwrap();
    assert_eq!(page["items"][0]["title"], "login", "{page}");

    let (st, denied) = mcp_post(&app, "invalid", "server/discover", json!({}), 4).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "{denied}");
});

db_test!(mcp_write_tools_and_scope_403, |pool, dir| {
    let (_state, app, session) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let run_id = seed_failed_run(&app, &session).await;
    triage::triage_run(&pool, run_id).await.unwrap();
    let cluster_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    let write_token = mint_scoped_token(
        &app,
        &session,
        &["cases.read", "cases.write", "results.write", "runs.write"],
    )
    .await;
    let read_token = mint_scoped_token(&app, &session, &["cases.read"]).await;

    // triage_run = run + clusters (no duplicate SQL)
    let (st, triage) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "triage_run",
            "arguments": { "run_id": run_id, "limit": 50 }
        }),
        1,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{triage}");
    let summary: Value =
        serde_json::from_str(triage["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(summary["run"]["id"], run_id.to_string());
    assert_eq!(
        summary["clusters"]["items"][0]["id"],
        cluster_id.to_string()
    );

    // report_results via shared ingest
    let (st, reported) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "report_results",
            "arguments": {
                "run_id": run_id,
                "dry_run": true,
                "results": [{
                    "case_title": "login",
                    "status": "failed",
                    "raw_failure": {
                        "type": "AssertionError",
                        "message": "Expected 200 got 500"
                    }
                }]
            }
        }),
        2,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{reported}");
    let bulk: Value =
        serde_json::from_str(reported["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(bulk["matched"], 1);
    assert_eq!(bulk["dry_run"], true);

    // draft label (shadow)
    let (st, label) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "suggest_cluster_label",
            "arguments": {
                "cluster_id": cluster_id,
                "label": "product_bug",
                "rationale": "agent draft"
            }
        }),
        3,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{label}");
    let label_body: Value =
        serde_json::from_str(label["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(label_body["shadow"], true);
    let shadow: bool = sqlx::query_scalar("SELECT shadow FROM cluster_labels WHERE id = $1::uuid")
        .bind(label_body["label_id"].as_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(shadow);
    // Not effective
    let (st, detail) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &session, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(detail["cluster"]["effective_label"].is_null());

    // draft defect
    let (st, defect) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "suggest_cluster_defect",
            "arguments": {
                "cluster_id": cluster_id,
                "url": "https://example.test/BUG-1",
                "title": "login 500"
            }
        }),
        4,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{defect}");
    let defects: i64 =
        sqlx::query_scalar("SELECT count(*) FROM result_defects WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(defects, 0);
    let drafts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cluster_defect_suggestions WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(drafts, 1);
    let (st, detail_after) = send(
        &app,
        auth("GET", &format!("/clusters/{cluster_id}"), &session, None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        detail_after["defect_suggestion"]["url"],
        "https://example.test/BUG-1"
    );

    // quarantine suggestion
    let (st, quar) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "suggest_cluster_quarantine",
            "arguments": { "cluster_id": cluster_id, "reason": "flake candidate" }
        }),
        5,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{quar}");

    // cases.read cannot report_results → HTTP 403
    let (st, forbidden) = mcp_post(
        &app,
        &read_token,
        "tools/call",
        json!({
            "name": "report_results",
            "arguments": {
                "run_id": run_id,
                "dry_run": true,
                "results": [{ "case_title": "login", "status": "passed" }]
            }
        }),
        6,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{forbidden}");

    // cases.read cannot suggest label → 403
    let (st, forbidden_label) = mcp_post(
        &app,
        &read_token,
        "tools/call",
        json!({
            "name": "suggest_cluster_label",
            "arguments": { "cluster_id": cluster_id, "label": "flaky" }
        }),
        7,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{forbidden_label}");

    // cases.read can still triage_run
    let (st, ok_read) = mcp_post(
        &app,
        &read_token,
        "tools/call",
        json!({
            "name": "triage_run",
            "arguments": { "run_id": run_id, "limit": 10 }
        }),
        8,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ok_read}");
});

db_test!(defect_url_rejects_non_http_on_rest_and_mcp, |pool, dir| {
    let (_state, app, session) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let run_id = seed_failed_run(&app, &session).await;
    triage::triage_run(&pool, run_id).await.unwrap();
    let cluster_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let write_token = mint_scoped_token(
        &app,
        &session,
        &["cases.read", "cases.write", "results.write", "runs.write"],
    )
    .await;

    let (st, rest) = send(
        &app,
        auth(
            "POST",
            &format!("/clusters/{cluster_id}/defects"),
            &session,
            Some(r#"{"url":"javascript:alert(1)","title":"xss"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{rest}");

    let (st, mcp) = mcp_post(
        &app,
        &write_token,
        "tools/call",
        json!({
            "name": "suggest_cluster_defect",
            "arguments": {
                "cluster_id": cluster_id,
                "url": "javascript:alert(1)",
                "title": "xss"
            }
        }),
        1,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{mcp}");
    assert_eq!(mcp["error"]["code"], -32602, "{mcp}");
    assert!(
        mcp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("http or https"),
        "{mcp}"
    );
    let drafts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cluster_defect_suggestions WHERE cluster_id = $1")
            .bind(cluster_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(drafts, 0);
});

db_test!(
    mcp_rejects_missing_or_mismatched_tool_headers,
    |pool, dir| {
        let (_state, app, session) = boot(pool.clone(), &dir, AiConfig::default()).await;
        let run_id = seed_failed_run(&app, &session).await;
        let write_token = mint_scoped_token(
            &app,
            &session,
            &["cases.read", "cases.write", "results.write", "runs.write"],
        )
        .await;
        let read_token = mint_scoped_token(&app, &session, &["cases.read"]).await;
        let report_params = json!({
            "name": "report_results",
            "arguments": {
                "run_id": run_id,
                "dry_run": true,
                "results": [{ "case_title": "login", "status": "passed" }]
            }
        });

        // Missing Mcp-Method: rmcp rejects before dispatch (cannot bypass scope gate).
        let (st, missing_method) = mcp_post_raw(
            &app,
            &write_token,
            "tools/call",
            report_params.clone(),
            1,
            None,
            Some("report_results"),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{missing_method}");

        // Missing Mcp-Name on tools/call: rejected before dispatch.
        let (st, missing_name) = mcp_post_raw(
            &app,
            &write_token,
            "tools/call",
            report_params.clone(),
            2,
            Some("tools/call"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{missing_name}");

        // Spoofed Mcp-Name (list_runs) with body calling report_results: rmcp rejects mismatch.
        // cases.read holds list_runs scope — would bypass middleware if headers were trusted alone.
        let (st, mismatched) = mcp_post_raw(
            &app,
            &read_token,
            "tools/call",
            report_params,
            3,
            Some("tools/call"),
            Some("list_runs"),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{mismatched}");
    }
);

fn assert_mcp_forbidden(resp: &Value) {
    let err = resp
        .get("error")
        .unwrap_or_else(|| panic!("expected JSON-RPC error, got {resp}"));
    let msg = err["message"].as_str().unwrap_or("").to_ascii_lowercase();
    assert!(
        msg.contains("forbidden"),
        "expected forbidden MCP error, got {resp}"
    );
}

db_test!(mcp_bound_token_forbids_every_foreign_tool, |pool, dir| {
    let (_state, app, session) = boot(pool.clone(), &dir, AiConfig::default()).await;

    let (st, proj_a) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &session,
            Some(&json!({"key":"mcpA","name":"mcpA"}).to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{proj_a}");
    let a = proj_a["id"].as_str().unwrap().to_string();

    let (st, proj_b) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &session,
            Some(&json!({"key":"mcpB","name":"mcpB"}).to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{proj_b}");
    let _ = proj_b;

    let run_b = seed_failed_run(&app, &session).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_b}"), &session, None)).await;
    let foreign_project = run["project_id"].as_str().unwrap().to_string();
    triage::triage_run(&pool, run_b).await.unwrap();
    let cluster_b: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_b)
            .fetch_one(&pool)
            .await
            .unwrap();

    let (st, tok) = send(
        &app,
        auth(
            "POST",
            "/auth/tokens",
            &session,
            Some(
                &json!({
                    "name": "bound",
                    "scopes": ["admin"],
                    "project_id": a
                })
                .to_string(),
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{tok}");
    let bound = tok["token"].as_str().unwrap();

    let (st, listed) = mcp_post(
        &app,
        bound,
        "tools/call",
        json!({ "name": "list_projects", "arguments": { "limit": 50 } }),
        1,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{listed}");
    assert!(listed.get("error").is_none(), "{listed}");
    let text = listed["result"]["content"][0]["text"].as_str().unwrap();
    let page: Value = serde_json::from_str(text).unwrap();
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![a.as_str()]);

    let foreign_calls: Vec<(&str, Value)> = vec![
        (
            "find_cases",
            json!({ "project_id": foreign_project, "limit": 10 }),
        ),
        (
            "list_runs",
            json!({ "project_id": foreign_project, "limit": 10 }),
        ),
        ("get_run", json!({ "run_id": run_b })),
        ("list_clusters", json!({ "run_id": run_b, "limit": 10 })),
        ("triage_run", json!({ "run_id": run_b, "limit": 10 })),
        (
            "flaky_tests",
            json!({ "project_id": foreign_project, "limit": 10 }),
        ),
        (
            "get_requirement_coverage",
            json!({ "project_id": foreign_project }),
        ),
        (
            "recommend_cases_for_diff",
            json!({ "project_id": foreign_project, "changed_files": ["a.rs"] }),
        ),
        (
            "similar_failures",
            json!({ "cluster_id": cluster_b, "limit": 5 }),
        ),
        (
            "report_results",
            json!({
                "run_id": run_b,
                "results": [{"case_title": "login", "status": "passed"}],
                "dry_run": true
            }),
        ),
        (
            "suggest_cluster_label",
            json!({ "cluster_id": cluster_b, "label": "flaky", "rationale": "t" }),
        ),
        (
            "suggest_cluster_defect",
            json!({
                "cluster_id": cluster_b,
                "url": "https://example.com/d",
                "title": "d"
            }),
        ),
        (
            "suggest_cluster_quarantine",
            json!({ "cluster_id": cluster_b, "reason": "flake" }),
        ),
    ];

    for (i, (name, args)) in foreign_calls.into_iter().enumerate() {
        let (st, denied) = mcp_post(
            &app,
            bound,
            "tools/call",
            json!({ "name": name, "arguments": args }),
            (i as i64) + 2,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{name}: {denied}");
        assert_mcp_forbidden(&denied);
    }
});
