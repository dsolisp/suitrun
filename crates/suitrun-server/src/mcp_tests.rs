//! Compact MCP Streamable HTTP tests.

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::config::AiConfig;
use crate::test_support::{auth, boot, seed_failed_run, send};

async fn mcp_post(
    app: &axum::Router,
    token: &str,
    method: &str,
    mut params: Value,
    id: i64,
) -> (StatusCode, Value) {
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    if let Some(obj) = params.as_object_mut() {
        obj.insert("_meta".into(), meta);
    } else {
        params = json!({ "_meta": meta });
    }
    let tool_name = params
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_owned);
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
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
    headers.insert("mcp-method", method.parse().unwrap());
    if let Some(name) = tool_name {
        headers.insert("mcp-name", name.parse().unwrap());
    }
    send(app, req).await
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

    let (st, minted) = send(
        &app,
        auth(
            "POST",
            "/auth/tokens",
            &token,
            Some(r#"{"name":"deny","scopes":["results.write"]}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{minted}");
    let deny = minted["token"].as_str().unwrap();

    let (st, denied) = mcp_post(
        &app,
        deny,
        "tools/call",
        json!({
            "name": "find_cases",
            "arguments": { "project_id": pid }
        }),
        4,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{denied}");
});
