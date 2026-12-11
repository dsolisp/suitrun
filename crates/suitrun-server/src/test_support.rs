//! Shared HTTP helpers for crate integration tests.

use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::State as AxumState;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use tracing::Subscriber;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::config::{AiConfig, Config};
use crate::state::AppState;

pub fn cfg(dir: &Path, ai: AiConfig) -> Config {
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        attachment_dir: dir.to_path_buf(),
        web_dist: None,
        public_url: Some("http://suitrun.test".into()),
        oidc_issuer: None,
        oidc_client_id: None,
        oidc_client_secret: None,
        oidc_allowed_domains: vec![],
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        github_token: None,
        ai,
    }
}

/// Multipart body with a `kind` field and a file part (result artifacts).
pub fn multipart_artifact(
    kind: &str,
    filename: &str,
    content_type: &str,
    data: &[u8],
) -> (String, Vec<u8>) {
    let boundary = "----suitruntestboundary";
    let mut body = Vec::new();
    body.extend(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\n{kind}\r\n")
            .into_bytes(),
    );
    body.extend(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .into_bytes(),
    );
    body.extend_from_slice(data);
    body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// Tiny solid PNG for visual tests.
pub fn solid_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;
    let img = RgbaImage::from_pixel(w, h, Rgba(rgba));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

pub async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    (
        status,
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        },
    )
}

/// Like [`send`] but keeps the raw body text (NDJSON / empty 200).
pub async fn send_text(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// MCP Streamable HTTP JSON-RPC POST (sets discover/tool headers).
pub async fn mcp_post(
    app: &Router,
    token: &str,
    method: &str,
    params: Value,
    id: i64,
) -> (StatusCode, Value) {
    let tool_name = params
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_owned);
    mcp_post_raw(
        app,
        token,
        method,
        params,
        id,
        Some(method),
        tool_name.as_deref(),
    )
    .await
}

/// Like [`mcp_post`], but allows omitting or spoofing `Mcp-Method` / `Mcp-Name`.
pub async fn mcp_post_raw(
    app: &Router,
    token: &str,
    method: &str,
    mut params: Value,
    id: i64,
    header_method: Option<&str>,
    header_name: Option<&str>,
) -> (StatusCode, Value) {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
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
    if let Some(m) = header_method {
        headers.insert("mcp-method", m.parse().unwrap());
    }
    if let Some(n) = header_name {
        headers.insert("mcp-name", n.parse().unwrap());
    }
    send(app, req).await
}

pub fn auth(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    auth_with(method, uri, token, body, None)
}

pub fn auth_with(
    method: &str,
    uri: &str,
    token: &str,
    body: Option<&str>,
    idempotency_key: Option<&str>,
) -> Request<Body> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(k) = idempotency_key {
        b = b.header("idempotency-key", k);
    }
    if let Some(body) = body {
        b.header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    }
}

#[derive(Clone)]
struct MockOpenAi {
    requests: Arc<Mutex<Vec<Value>>>,
    body: Value,
}

/// Deterministic 768-d bag-of-tokens embedding for tests (no network model).
pub fn mock_embedding_vector(text: &str) -> Vec<f32> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let dim = crate::embeddings::EMBEDDING_DIM;
    let mut v = vec![0.0f32; dim];
    for tok in text.split_whitespace() {
        let mut h = DefaultHasher::new();
        tok.hash(&mut h);
        let i = (h.finish() as usize) % dim;
        v[i] += 1.0;
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    for x in &mut v {
        *x /= norm;
    }
    v
}

/// OpenAI-compatible chat + embeddings mock. Returns base URL ending in `/v1`.
pub async fn mock_openai(body: Value) -> (String, Arc<Mutex<Vec<Value>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let state = MockOpenAi {
        requests: requests.clone(),
        body,
    };
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |AxumState(state): AxumState<MockOpenAi>, Json(req): Json<Value>| async move {
                    state.requests.lock().unwrap().push(req);
                    Json(json!({"choices":[{"message":{"content": state.body.to_string()}}]}))
                        .into_response()
                },
            ),
        )
        .route(
            "/v1/embeddings",
            post(
                |AxumState(state): AxumState<MockOpenAi>, Json(req): Json<Value>| async move {
                    state.requests.lock().unwrap().push(req.clone());
                    let input = req.get("input").and_then(Value::as_str).unwrap_or_default();
                    Json(json!({
                        "data": [{
                            "embedding": mock_embedding_vector(input),
                            "index": 0
                        }]
                    }))
                    .into_response()
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v1"), requests)
}

pub async fn boot(pool: sqlx::PgPool, dir: &Path, ai: AiConfig) -> (AppState, Router, String) {
    boot_config(pool, cfg(dir, ai)).await
}

pub async fn boot_config(pool: sqlx::PgPool, config: Config) -> (AppState, Router, String) {
    boot_app(AppState::new(pool, config)).await
}

pub async fn boot_app(state: AppState) -> (AppState, Router, String) {
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router(state.clone());
    let (_, login) = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"email":"admin@suitrun.local","password":"adminadmin"}"#,
            ))
            .unwrap(),
    )
    .await;
    let token = login["token"].as_str().unwrap().to_string();
    (state, app, token)
}

#[derive(Debug, Clone)]
pub struct SeededCase {
    pub case_id: Uuid,
    pub test_id: Uuid,
    pub external_key: String,
}

#[derive(Debug, Clone)]
pub struct SeededRunFixture {
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub cases: Vec<SeededCase>,
}

/// Project + folder + N cases + open run with tests. Shared by bulk/purge fixtures.
pub async fn seed_run_with_cases(app: &Router, token: &str, titles: &[&str]) -> SeededRunFixture {
    let key = format!("s{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        app,
        auth(
            "POST",
            "/projects",
            token,
            Some(&format!(r#"{{"key":"{key}","name":"S"}}"#)),
        ),
    )
    .await;
    let project_id = Uuid::parse_str(project["id"].as_str().unwrap()).unwrap();
    let (_, folders) = send(
        app,
        auth(
            "GET",
            &format!("/projects/{project_id}/folders"),
            token,
            None,
        ),
    )
    .await;
    let folder = folders["items"][0]["id"].as_str().unwrap();
    let mut cases = Vec::with_capacity(titles.len());
    for title in titles {
        let (st, case) = send(
            app,
            auth(
                "POST",
                &format!("/projects/{project_id}/cases"),
                token,
                Some(&format!(
                    r#"{{"folder_id":"{folder}","title":{}}}"#,
                    serde_json::to_string(title).unwrap()
                )),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{case}");
        cases.push(SeededCase {
            case_id: Uuid::parse_str(case["id"].as_str().unwrap()).unwrap(),
            test_id: Uuid::nil(),
            external_key: case["external_key"].as_str().unwrap().to_string(),
        });
    }
    let (_, run) = send(
        app,
        auth(
            "POST",
            &format!("/projects/{project_id}/runs"),
            token,
            Some(r#"{"name":"n","include_all":true}"#),
        ),
    )
    .await;
    let run_id = Uuid::parse_str(run["id"].as_str().unwrap()).unwrap();
    let (_, tests) = send(
        app,
        auth("GET", &format!("/runs/{run_id}/tests"), token, None),
    )
    .await;
    let items = tests["items"].as_array().unwrap();
    for (i, c) in cases.iter_mut().enumerate() {
        c.test_id = Uuid::parse_str(items[i]["id"].as_str().unwrap()).unwrap();
    }
    SeededRunFixture {
        project_id,
        run_id,
        cases,
    }
}

/// One case + open run + failed result via the HTTP API. Returns `run_id`.
pub async fn seed_failed_run(app: &Router, token: &str) -> Uuid {
    let fx = seed_run_with_cases(app, token, &["login"]).await;
    let body = json!({
        "status": "failed",
        "raw_failure": {
            "type": "AssertionError",
            "message": "Expected 200 got 500",
            "stack": "at LoginPage.submit(LoginPage.ts:42)"
        }
    });
    let (st, res) = send(
        app,
        auth(
            "POST",
            &format!("/tests/{}/results", fx.cases[0].test_id),
            token,
            Some(&body.to_string()),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{res}");
    fx.run_id
}

pub async fn count(pool: &sqlx::PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

pub async fn exec(pool: &sqlx::PgPool, sql: &str) {
    sqlx::query(sql).execute(pool).await.unwrap();
}

pub fn backdate(path: &Path, age: Duration) {
    std::fs::File::open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

struct SqlxCountLayer(Arc<AtomicU64>);

impl<S> Layer<S> for SqlxCountLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        if event.metadata().target().starts_with("sqlx::query") {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Count sqlx statements while `f` runs. Use from `current_thread` tests with `set_default`.
pub async fn with_sqlx_count<F, Fut, T>(f: F) -> (T, u64)
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    static LOG_TRACER: std::sync::Once = std::sync::Once::new();
    LOG_TRACER.call_once(|| {
        let _ = tracing_log::LogTracer::builder()
            .with_max_level(log::LevelFilter::Debug)
            .init();
    });
    let counter = Arc::new(AtomicU64::new(0));
    let subscriber = tracing_subscriber::registry()
        .with(SqlxCountLayer(counter.clone()))
        .with(tracing_subscriber::filter::filter_fn(|meta| {
            meta.target().starts_with("sqlx::query")
        }));
    let _guard = tracing::subscriber::set_default(subscriber);
    let out = f().await;
    (out, counter.load(Ordering::Relaxed))
}
