//! Postgres HTTP contracts required by issue #5.
//! Needs `DATABASE_URL` (CI sets it; Compose user can CREATE DATABASE).
//! Evidence/artifacts and run-close enqueue live in unit tests already on main.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use suitrun::api;
use suitrun::auth;
use suitrun::config::Config;
use suitrun::state::AppState;

fn config() -> Config {
    let dir = std::env::temp_dir().join(format!("suitrun-api-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        jwt_secret: "test-secret".into(),
        attachment_dir: dir,
        web_dist: None,
        public_url: None,
        oidc_issuer: None,
        oidc_client_id: None,
        oidc_client_secret: None,
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        ai: Default::default(),
    }
}

async fn json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body()).await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

fn req(method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&v).unwrap()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

async fn boot(pool: PgPool) -> (Router, String) {
    let state = AppState::new(pool, config());
    auth::bootstrap_admin(&state).await.unwrap();
    let app = api::router(state);
    let (status, login) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"admin@suitrun.local","password":"adminadmin"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login}");
    (app, login["token"].as_str().unwrap().to_string())
}

async fn seed(app: &Router, session: &str) -> (String, String, String, String) {
    let key = format!("k{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = json(
        app,
        req(
            "POST",
            "/projects",
            Some(session),
            Some(json!({"key": key, "name": "IT"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    let (status, folders) = json(
        app,
        req(
            "GET",
            &format!("/projects/{project_id}/folders"),
            Some(session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders["items"][0]["id"].as_str().unwrap();
    let title = format!("Title {}", &Uuid::new_v4().simple().to_string()[..6]);

    let (status, case) = json(
        app,
        req(
            "POST",
            &format!("/projects/{project_id}/cases"),
            Some(session),
            Some(json!({"folder_id": folder_id, "title": title})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{case}");
    let external_key = case["external_key"].as_str().unwrap().to_string();

    let (status, run) = json(
        app,
        req(
            "POST",
            &format!("/projects/{project_id}/runs"),
            Some(session),
            Some(json!({"name":"ci","include_all":true})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();

    let (status, tests) = json(
        app,
        req("GET", &format!("/runs/{run_id}/tests"), Some(session), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tests}");
    let test_id = tests["items"][0]["id"].as_str().unwrap().to_string();
    (external_key, title, run_id, test_id)
}

async fn mint(app: &Router, session: &str, scopes: &[&str]) -> String {
    let (status, tok) = json(
        app,
        req(
            "POST",
            "/auth/tokens",
            Some(session),
            Some(json!({"name":"t","scopes": scopes})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{tok}");
    tok["token"].as_str().unwrap().to_string()
}

#[sqlx::test(migrations = "./migrations")]
async fn health_and_auth_errors(pool: PgPool) {
    let app = api::router(AppState::new(pool, config()));

    let (status, body) = json(&app, req("GET", "/health", None, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    for (label, request) in [
        (
            "bad password",
            req(
                "POST",
                "/auth/login",
                None,
                Some(json!({"email":"admin@suitrun.local","password":"nope"})),
            ),
        ),
        ("no bearer", req("GET", "/projects", None, None)),
    ] {
        let (status, body) = json(&app, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{label}: {body}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn results_write_scope_required_to_ingest(pool: PgPool) {
    let (app, session) = boot(pool).await;
    let (_key, _title, _run_id, test_id) = seed(&app, &session).await;
    let write = mint(&app, &session, &["results.write"]).await;
    let read = mint(&app, &session, &["cases.read"]).await;

    let (status, ok) = json(
        &app,
        req(
            "POST",
            &format!("/tests/{test_id}/results"),
            Some(&write),
            Some(json!({
                "status":"failed",
                "env":"ci",
                "commit_sha":"abc",
                "branch":"main",
                "attempt":1,
                "raw_failure":{"type":"E","message":"boom"}
            })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ok}");
    assert_eq!(ok["env"], "ci");
    assert_eq!(ok["raw_failure"]["message"], "boom");

    let (status, denied) = json(
        &app,
        req(
            "POST",
            &format!("/tests/{test_id}/results"),
            Some(&read),
            Some(json!({"status":"passed"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
}

#[sqlx::test(migrations = "./migrations")]
async fn bulk_match_unmatched_and_idempotency(pool: PgPool) {
    let (app, session) = boot(pool.clone()).await;
    let (external_key, title, run_id, _) = seed(&app, &session).await;
    let token = mint(&app, &session, &["results.write"]).await;

    let body = json!({
        "results": [
            {"case_external_key": external_key, "status":"failed", "comment":"by-key", "env":"stg"},
            {"case_title": title, "status":"passed", "comment":"by-title"},
            {"case_external_key":"MISSING", "status":"failed"}
        ]
    });
    let uri = format!("/runs/{run_id}/results/bulk");
    let make = |payload: &Value| {
        Request::builder()
            .method("POST")
            .uri(&uri)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("idempotency-key", "idem-1")
            .body(Body::from(serde_json::to_vec(payload).unwrap()))
            .unwrap()
    };

    let (status, first) = json(&app, make(&body)).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["created"], 2);
    assert_eq!(first["matched"], 2);
    assert_eq!(first["unmatched"].as_array().unwrap().len(), 1);

    let env: Option<String> =
        sqlx::query_scalar("SELECT env FROM results WHERE comment = 'by-key'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(env.as_deref(), Some("stg"));

    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, replay) = json(&app, make(&body)).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay, first);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before);

    let mut conflict_body = body.clone();
    conflict_body["results"][0]["comment"] = json!("mutated");
    let (status, conflict) = json(&app, make(&conflict_body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
}

#[sqlx::test(migrations = "./migrations")]
async fn create_run_batches_cases_and_preserves_step_shape(pool: PgPool) {
    let (app, session) = boot(pool.clone()).await;
    let key = format!("n{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = json(
        &app,
        req(
            "POST",
            "/projects",
            Some(&session),
            Some(json!({"key": key, "name": "N+1"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap();
    let (status, folders) = json(
        &app,
        req(
            "GET",
            &format!("/projects/{pid}/folders"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders["items"][0]["id"].as_str().unwrap();

    let mut case_ids = Vec::new();
    for title in ["alpha", "beta", "gamma"] {
        let (status, case) = json(
            &app,
            req(
                "POST",
                &format!("/projects/{pid}/cases"),
                Some(&session),
                Some(json!({
                    "folder_id": folder_id,
                    "title": title,
                    "steps": [
                        {"action": format!("{title}-1"), "expected": "ok"},
                        {"action": format!("{title}-2"), "expected": "still-ok"}
                    ]
                })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{case}");
        case_ids.push(case["id"].as_str().unwrap().to_string());
    }

    let (status, detail) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}", case_ids[0]),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let steps = detail["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["position"], 0);
    assert_eq!(steps[0]["action"], "alpha-1");
    assert_eq!(steps[1]["expected"], "still-ok");

    let ordered = vec![
        case_ids[2].clone(),
        Uuid::new_v4().to_string(),
        case_ids[0].clone(),
    ];
    let (status, run) = json(
        &app,
        req(
            "POST",
            &format!("/projects/{pid}/runs"),
            Some(&session),
            Some(json!({"name":"batched","case_ids": ordered})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    assert_eq!(run["test_count"], 2);
    let run_id = run["id"].as_str().unwrap();

    let (status, got) = json(
        &app,
        req("GET", &format!("/runs/{run_id}"), Some(&session), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["test_count"], 2);

    let (status, tests) = json(
        &app,
        req(
            "GET",
            &format!("/runs/{run_id}/tests"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tests}");
    let items = tests["items"].as_array().unwrap();
    assert_eq!(items[0]["case_id"], case_ids[2]);
    assert_eq!(items[0]["position"], 0);
    assert_eq!(items[1]["case_id"], case_ids[0]);
    assert_eq!(items[1]["position"], 1);

    let linked: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM tests t
        JOIN cases c ON c.id = t.case_id
        JOIN case_versions v ON v.id = t.case_version_id
          AND v.case_id = c.id AND v.version = c.current_version
        WHERE t.run_id = $1
        "#,
    )
    .bind(Uuid::parse_str(run_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn list_endpoints_clamp_limit_and_paginate(pool: PgPool) {
    let (app, session) = boot(pool).await;
    let key = format!("p{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = json(
        &app,
        req(
            "POST",
            "/projects",
            Some(&session),
            Some(json!({"key": key, "name": "Page"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap();
    let (status, folders) = json(
        &app,
        req(
            "GET",
            &format!("/projects/{pid}/folders"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders["items"][0]["id"].as_str().unwrap();

    for i in 0..3 {
        let (status, _) = json(
            &app,
            req(
                "POST",
                &format!("/projects/{pid}/cases"),
                Some(&session),
                Some(json!({"folder_id": folder_id, "title": format!("c{i}")})),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (status, page) = json(
        &app,
        req(
            "GET",
            &format!("/projects/{pid}/cases?limit=500&offset=0"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["limit"], 200);
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"].as_array().unwrap().len(), 3);

    let (status, page2) = json(
        &app,
        req(
            "GET",
            &format!("/projects/{pid}/cases?limit=2&offset=2"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(page2["limit"], 2);
    assert_eq!(page2["offset"], 2);
    assert_eq!(page2["total"], 3);
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
}
