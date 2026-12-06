//! Compact MCP Streamable HTTP tests.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::auth;
use crate::config::AiConfig;
use crate::test_support::{auth, boot, send};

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

async fn mcp_post(
    app: &axum::Router,
    token: &str,
    method: &str,
    body: &str,
    tool_name: Option<&str>,
) -> (StatusCode, Value) {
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
    let res = app
        .clone()
        .oneshot(b.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    if bytes.is_empty() {
        return (status, Value::Null);
    }
    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
        return (status, v);
    }
    let text = String::from_utf8_lossy(&bytes);
    let v = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("data: ")
                .and_then(|d| serde_json::from_str(d).ok())
        })
        .unwrap_or_else(|| json!({ "raw": text }));
    (status, v)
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
    let result = discover.get("result").cloned().unwrap_or(discover.clone());
    assert!(
        result.to_string().contains("2026-07-28"),
        "discover={result}"
    );

    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(r#"{"key":"mcp","name":"MCP"}"#),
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
    let (st, _) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder}","title":"login flow"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, listed) = mcp_post(
        &app,
        &token,
        "tools/list",
        &rpc("tools/list", json!({}), 2),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{listed}");
    let empty = vec![];
    let tools = listed
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .unwrap_or(&empty);
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
        .collect();
    assert!(names.contains(&"find_cases"), "{names:?}");
    assert!(names.contains(&"list_clusters"), "{names:?}");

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
    let text = found
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    assert!(text.to_lowercase().contains("login"), "{found}");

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
    assert_eq!(st, StatusCode::OK, "{denied}");
    let err = denied.get("error").cloned().unwrap_or(Value::Null);
    assert!(
        err.to_string().to_lowercase().contains("forbidden") || err.to_string().contains("scope"),
        "denied={denied}"
    );
});
