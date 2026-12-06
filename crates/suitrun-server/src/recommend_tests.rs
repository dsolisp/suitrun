//! Shadow-mode recommend integration tests.

use axum::http::StatusCode;
use serde_json::json;

use crate::config::AiConfig;
use crate::test_support::{auth, boot, mcp_post, seed_failed_run, send};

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
