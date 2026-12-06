//! Compact MCP Streamable HTTP tests.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};

use crate::auth;
use crate::config::AiConfig;
use crate::test_support::{auth, boot, seed_failed_run, send};

fn rpc(method: &str, mut params: Value, id: i64) -> String {
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    if let Some(obj) = params.as_object_mut() {
        obj.insert("_meta".into(), meta);
    } else {
        params = json!({ "_meta": meta });
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
    .to_string()
}

fn mcp_req(token: &str, method: &str, body: &str, tool_name: Option<&str>) -> Request<Body> {
    let mut b = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "127.0.0.1")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", method);
    if let Some(name) = tool_name {
        b = b.header("mcp-name", name);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

async fn mcp_post(
    app: &axum::Router,
    token: &str,
    method: &str,
    body: &str,
    tool_name: Option<&str>,
) -> (StatusCode, Value) {
    send(app, mcp_req(token, method, body, tool_name)).await
}

db_test!(mcp_discover_tools_authz_and_find_cases, |pool, dir| {
    let (state, app, token) = boot(pool.clone(), &dir, AiConfig::default()).await;

    let (st, discover) = mcp_post(
        &app,
        &token,
        "server/discover",
        &rpc("server/discover", json!({}), 1),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{discover}");
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!(["2026-07-28"]),
        "{discover}"
    );

    let run_id = seed_failed_run(&app, &token).await;
    let (_, run) = send(&app, auth("GET", &format!("/runs/{run_id}"), &token, None)).await;
    let pid = run["project_id"].as_str().unwrap();

    let (st, listed) = mcp_post(
        &app,
        &token,
        "tools/list",
        &rpc("tools/list", json!({}), 2),
        None,
    )
    .await;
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

    let call = rpc(
        "tools/call",
        json!({
            "name": "find_cases",
            "arguments": { "project_id": pid, "q": "login", "limit": 10 }
        }),
        3,
    );
    let (st, found) = mcp_post(&app, &token, "tools/call", &call, Some("find_cases")).await;
    assert_eq!(st, StatusCode::OK, "{found}");
    let text = found["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    let page: Value = serde_json::from_str(text).unwrap();
    assert_eq!(page["items"][0]["title"], "login", "{page}");

    let admin_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("admin@suitrun.local")
        .fetch_one(&state.db)
        .await
        .unwrap();
    let raw = format!("sr_mcp_deny_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(
        r#"
        INSERT INTO api_tokens (user_id, name, token_hash, scopes)
        VALUES ($1, 'deny', $2, ARRAY['nope']::text[])
        "#,
    )
    .bind(admin_id)
    .bind(auth::hash_token(&raw))
    .execute(&state.db)
    .await
    .unwrap();

    let deny_call = rpc(
        "tools/call",
        json!({
            "name": "find_cases",
            "arguments": { "project_id": pid }
        }),
        4,
    );
    let (st, denied) = mcp_post(&app, &raw, "tools/call", &deny_call, Some("find_cases")).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{denied}");
});
