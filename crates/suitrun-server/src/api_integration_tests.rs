//! HTTP integration tests for the axum API against a real Postgres.
//!
//! Skipped when `DATABASE_URL` is unset. Covered here: health, session login,
//! scoped API tokens, project/run/result flows (including evidence columns),
//! bulk matching + idempotency, attachments, run close → triage enqueue, and
//! auth/validation error paths. Evidence artifact edge cases live in
//! `evidence_tests`; worker claim/retry live in `jobs`.

use std::path::Path;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::config::Config;
use crate::state::AppState;

fn test_config(dir: &Path) -> Config {
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        jwt_secret: "test-secret-api-integration".into(),
        attachment_dir: dir.to_path_buf(),
        web_dist: None,
        oidc_issuer: None,
        oidc_client_id: None,
        oidc_client_secret: None,
        public_url: "http://127.0.0.1".into(),
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
    }
}

async fn read_bytes(res: axum::response::Response) -> (StatusCode, Vec<u8>) {
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body())
        .await
        .expect("body")
        .to_bytes();
    (status, bytes.to_vec())
}

async fn read_json(res: axum::response::Response) -> (StatusCode, Value) {
    let (status, bytes) = read_bytes(res).await;
    if bytes.is_empty() {
        return (status, Value::Null);
    }
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.expect("response");
    read_json(res).await
}

fn json_req(method: &str, uri: &str, token: Option<&str>, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(body) = body {
        builder = builder.header("content-type", "application/json");
        builder.body(Body::from(body.to_string())).unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    }
}

fn json_req_idem(
    method: &str,
    uri: &str,
    token: &str,
    idem_key: &str,
    body: &str,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", idem_key)
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn multipart_attachment(
    owner_type: &str,
    owner_id: &str,
    project_id: &str,
    data: &[u8],
) -> (String, Vec<u8>) {
    let boundary = "----suitrunapitest";
    let mut body = Vec::new();
    for (name, value) in [
        ("owner_type", owner_type),
        ("owner_id", owner_id),
        ("project_id", project_id),
    ] {
        body.extend(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .into_bytes(),
        );
    }
    body.extend(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"note.txt\"\r\nContent-Type: text/plain\r\n\r\n"
        )
        .into_bytes(),
    );
    body.extend_from_slice(data);
    body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

struct Seeded {
    app: Router,
    session: String,
    project_id: String,
    case_id: String,
    external_key: String,
    case_title: String,
    run_id: String,
    test_id: String,
}

async fn boot(pool: &sqlx::PgPool, dir: &Path) -> Router {
    let state = AppState::new(pool.clone(), test_config(dir));
    auth::bootstrap_admin(&state).await.expect("admin");
    api::router().with_state(state)
}

async fn login(app: &Router) -> String {
    let (status, body) = send(
        app,
        json_req(
            "POST",
            "/auth/login",
            None,
            Some(r#"{"email":"admin@suitrun.local","password":"adminadmin"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn seed(pool: &sqlx::PgPool, dir: &Path) -> Seeded {
    let app = boot(pool, dir).await;
    let session = login(&app).await;

    let key = format!("it{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = send(
        &app,
        json_req(
            "POST",
            "/projects",
            Some(&session),
            Some(&format!(r#"{{"key":"{key}","name":"API IT"}}"#)),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    let (status, folders) = send(
        &app,
        json_req(
            "GET",
            &format!("/projects/{project_id}/folders"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders[0]["id"].as_str().unwrap();

    let title = format!("Login works {}", &Uuid::new_v4().simple().to_string()[..6]);
    let (status, case) = send(
        &app,
        json_req(
            "POST",
            &format!("/projects/{project_id}/cases"),
            Some(&session),
            Some(&format!(
                r#"{{"folder_id":"{folder_id}","title":"{title}"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{case}");
    let case_id = case["id"].as_str().unwrap().to_string();
    let external_key = case["external_key"].as_str().unwrap().to_string();

    let (status, run) = send(
        &app,
        json_req(
            "POST",
            &format!("/projects/{project_id}/runs"),
            Some(&session),
            Some(r#"{"name":"ci","include_all":true}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();

    let (status, tests) = send(
        &app,
        json_req("GET", &format!("/runs/{run_id}/tests"), Some(&session), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tests}");
    let test_id = tests[0]["id"].as_str().unwrap().to_string();

    Seeded {
        app,
        session,
        project_id,
        case_id,
        external_key,
        case_title: title,
        run_id,
        test_id,
    }
}

async fn mint_token(app: &Router, session: &str, name: &str, scopes: &[&str]) -> String {
    let scopes_json = scopes
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(",");
    let (status, token) = send(
        app,
        json_req(
            "POST",
            "/auth/tokens",
            Some(session),
            Some(&format!(r#"{{"name":"{name}","scopes":[{scopes_json}]}}"#)),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    token["token"].as_str().unwrap().to_string()
}

db_test!(health_returns_ok, |_pool, _dir| {
    let app = api::router().with_state(AppState::new(
        // Health does not touch the DB; pool is still required to build state.
        // Use the isolated test pool from the harness.
        _pool,
        test_config(&_dir),
    ));
    let (status, body) = send(&app, json_req("GET", "/health", None, None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["service"], "suitrun");
});

db_test!(login_rejects_bad_credentials, |pool, dir| {
    let app = boot(&pool, &dir).await;
    let (status, body) = send(
        &app,
        json_req(
            "POST",
            "/auth/login",
            None,
            Some(r#"{"email":"admin@suitrun.local","password":"wrong-password"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["code"], "unauthorized");
});

db_test!(unauthenticated_request_is_unauthorized, |pool, dir| {
    let app = boot(&pool, &dir).await;
    let (status, body) = send(&app, json_req("GET", "/projects", None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
});

db_test!(results_write_scope_gates_ingest, |pool, dir| {
    let seeded = seed(&pool, &dir).await;
    let write_token = mint_token(
        &seeded.app,
        &seeded.session,
        "ci-write",
        &["results.write"],
    )
    .await;
    let read_token = mint_token(&seeded.app, &seeded.session, "ci-read", &["cases.read"]).await;

    let rich = r#"{
        "status":"failed",
        "comment":"scoped write",
        "env":"ci",
        "commit_sha":"deadbeef",
        "branch":"main",
        "attempt":1,
        "raw_failure":{"type":"Error","message":"boom","stack":"at t.js:1"}
    }"#;
    let (status, created) = send(
        &seeded.app,
        json_req(
            "POST",
            &format!("/tests/{}/results", seeded.test_id),
            Some(&write_token),
            Some(rich),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["env"], "ci");
    assert_eq!(created["commit_sha"], "deadbeef");
    assert_eq!(created["raw_failure"]["message"], "boom");

    let (status, denied) = send(
        &seeded.app,
        json_req(
            "POST",
            &format!("/tests/{}/results", seeded.test_id),
            Some(&read_token),
            Some(r#"{"status":"passed"}"#),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "cases.read must not ingest results: {denied}"
    );
    assert_eq!(denied["code"], "forbidden");

    // results.write also cannot manage projects — accidental broad grants fail here.
    let (status, project_denied) = send(
        &seeded.app,
        json_req(
            "POST",
            "/projects",
            Some(&write_token),
            Some(r#"{"key":"nope","name":"Nope"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{project_denied}");
});

db_test!(bulk_ingest_external_key_title_unmatched_and_idempotency, |pool, dir| {
    let seeded = seed(&pool, &dir).await;
    let token = mint_token(
        &seeded.app,
        &seeded.session,
        "bulk",
        &["results.write", "runs.write"],
    )
    .await;

    let bulk = format!(
        r#"{{
            "results":[
                {{
                    "case_external_key":"{}",
                    "status":"failed",
                    "comment":"by-key",
                    "env":"staging",
                    "commit_sha":"abc",
                    "branch":"release",
                    "attempt":2,
                    "raw_failure":{{"type":"Assert","message":"expected true","stack":"at a.js:2"}}
                }},
                {{
                    "case_title":"{}",
                    "status":"passed",
                    "comment":"by-title",
                    "elapsed_ms":9
                }},
                {{
                    "case_external_key":"MISSING-KEY",
                    "status":"failed",
                    "comment":"ghost"
                }}
            ]
        }}"#,
        seeded.external_key, seeded.case_title
    );

    let (status, first) = send(
        &seeded.app,
        json_req_idem(
            "POST",
            &format!("/runs/{}/results/bulk", seeded.run_id),
            &token,
            "bulk-idem-1",
            &bulk,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["created"], 2);
    assert_eq!(first["matched"], 2);
    assert_eq!(first["unmatched"].as_array().unwrap().len(), 1);
    assert_eq!(first["unmatched"][0]["key"], "MISSING-KEY");
    let created_results = first["created_results"].as_array().unwrap();
    assert_eq!(created_results.len(), 2);
    assert_eq!(created_results[0]["key"], seeded.external_key);

    let env: Option<String> =
        sqlx::query_scalar("SELECT env FROM results WHERE comment = 'by-key'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(env.as_deref(), Some("staging"));
    let message: Option<String> =
        sqlx::query_scalar("SELECT raw_failure->>'message' FROM results WHERE comment = 'by-key'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(message.as_deref(), Some("expected true"));

    let count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();

    let (status, replay) = send(
        &seeded.app,
        json_req_idem(
            "POST",
            &format!("/runs/{}/results/bulk", seeded.run_id),
            &token,
            "bulk-idem-1",
            &bulk,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay, first, "idempotent replay must return the stored body");
    let count_after: i64 = sqlx::query_scalar("SELECT count(*) FROM results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count_after, count_before, "replay must not insert again");

    let mutated = bulk.replacen("by-key", "by-key-mutated", 1);
    let (status, conflict) = send(
        &seeded.app,
        json_req_idem(
            "POST",
            &format!("/runs/{}/results/bulk", seeded.run_id),
            &token,
            "bulk-idem-1",
            &mutated,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "conflict");
});

db_test!(case_attachment_upload_and_download, |pool, dir| {
    let seeded = seed(&pool, &dir).await;
    let payload = b"attachment-bytes";
    let (content_type, body) = multipart_attachment(
        "case",
        &seeded.case_id,
        &seeded.project_id,
        payload,
    );
    let upload = seeded
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/attachments")
                .header("authorization", format!("Bearer {}", seeded.session))
                .header("content-type", content_type)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, file) = read_json(upload).await;
    assert_eq!(status, StatusCode::CREATED, "{file}");
    let attachment_id = file["id"].as_str().unwrap();

    let download = seeded
        .app
        .clone()
        .oneshot(json_req(
            "GET",
            &format!("/attachments/{attachment_id}"),
            Some(&seeded.session),
            None,
        ))
        .await
        .unwrap();
    let (status, bytes) = read_bytes(download).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, payload);
});

db_test!(closing_run_enqueues_triage_and_validation_errors, |pool, dir| {
    let seeded = seed(&pool, &dir).await;

    let (status, bad) = send(
        &seeded.app,
        json_req(
            "POST",
            &format!("/tests/{}/results", seeded.test_id),
            Some(&seeded.session),
            Some(r#"{"status":"failed","attempt":-1}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    assert_eq!(bad["code"], "bad_request");
    assert!(
        bad["detail"]
            .as_str()
            .unwrap_or("")
            .contains("attempt"),
        "{bad}"
    );

    let (status, closed) = send(
        &seeded.app,
        json_req(
            "PUT",
            &format!("/runs/{}", seeded.run_id),
            Some(&seeded.session),
            Some(r#"{"status":"closed"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["status"], "closed");

    let jobs: Vec<(String, String)> = sqlx::query_as(
        r#"
        SELECT kind, status FROM job_queue
        WHERE dedupe_key = $1
        "#,
    )
    .bind(&seeded.run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, "triage");
    assert_eq!(jobs[0].1, "pending");

    let (status, again) = send(
        &seeded.app,
        json_req(
            "PUT",
            &format!("/runs/{}", seeded.run_id),
            Some(&seeded.session),
            Some(r#"{"status":"closed"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE dedupe_key = $1")
            .bind(&seeded.run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1, "second close must not enqueue another triage job");
});
