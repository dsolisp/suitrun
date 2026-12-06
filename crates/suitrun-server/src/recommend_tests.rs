//! Compact integration tests for shadow-mode recommend.

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::config::AiConfig;
use crate::test_support::{auth, boot, send};

async fn mcp_call(app: &axum::Router, token: &str, name: &str, arguments: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    })
    .to_string();
    let mut req = auth("POST", "/mcp", token, Some(&body));
    let headers = req.headers_mut();
    headers.insert("host", "127.0.0.1".parse().unwrap());
    headers.insert(
        "accept",
        "application/json, text/event-stream".parse().unwrap(),
    );
    headers.insert("mcp-protocol-version", "2026-07-28".parse().unwrap());
    headers.insert("mcp-method", "tools/call".parse().unwrap());
    headers.insert("mcp-name", name.parse().unwrap());
    let (st, res) = send(app, req).await;
    assert_eq!(st, StatusCode::OK, "{res}");
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

db_test!(recommend_ranking_recall_risk_and_mcp, |pool, dir| {
    let (_state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;
    let key = format!("r{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"Rec"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (_, folders) = send(
        &app,
        auth("GET", &format!("/projects/{pid}/folders"), &token, None),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();

    let (st, login) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"login auth form"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{login}");
    let login_id = login["id"].as_str().unwrap();
    let login_key = login["external_key"].as_str().unwrap();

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
    let rid = req["id"].as_str().unwrap();
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/requirements/{rid}/cases"),
            &token,
            Some(&format!(r#"{{"case_ids":["{login_id}"]}}"#)),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Historical failure on login (before the shadow run).
    let (_, hist) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/runs"),
            &token,
            Some(r#"{"name":"hist","include_all":true}"#),
        ),
    )
    .await;
    let hist_id = hist["id"].as_str().unwrap();
    let (_, tests) = send(
        &app,
        auth("GET", &format!("/runs/{hist_id}/tests"), &token, None),
    )
    .await;
    let hist_login_tid = tests["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["external_key"] == login_key)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/tests/{hist_login_tid}/results"),
            &token,
            Some(r#"{"status":"failed","comment":"hist"}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Shadow run: login fails (should be recalled), cart fails (missed).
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
    for tid in tests["items"].as_array().unwrap() {
        let (st, _) = send(
            &app,
            auth(
                "POST",
                &format!("/tests/{}/results", tid["id"].as_str().unwrap()),
                &token,
                Some(r#"{"status":"failed","comment":"shadow"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let body = json!({
        "changed_files": ["src/auth/LoginPage.tsx", "src/billing/Invoice.ts"],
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
    assert!(!items.is_empty(), "{rec}");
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
        "cart must not match auth/billing tokens: {rec}"
    );

    let notes = rec["risk_notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().unwrap().contains("billing")),
        "{notes:?}"
    );

    let recall = &rec["recall"];
    assert_eq!(recall["total"], 2, "{rec}");
    assert_eq!(recall["hit"], 1, "{rec}");
    let missed = recall["missed"].as_array().unwrap();
    assert_eq!(missed.len(), 1, "{rec}");
    assert_eq!(missed[0]["external_key"], cart_key);
    assert_eq!(missed[0]["case_id"], cart_id);

    let mcp = mcp_call(
        &app,
        &token,
        "recommend_cases_for_diff",
        json!({
            "project_id": pid,
            "changed_files": ["src/auth/LoginPage.tsx", "src/billing/Invoice.ts"],
            "run_id": shadow_id
        }),
    )
    .await;
    assert_eq!(mcp["recommendations"], rec["recommendations"], "{mcp}");
    assert_eq!(mcp["risk_notes"], rec["risk_notes"]);
    assert_eq!(mcp["recall"], rec["recall"]);
});
