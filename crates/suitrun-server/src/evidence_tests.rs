use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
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
        jwt_secret: "test-secret".into(),
        attachment_dir: dir.to_path_buf(),
        web_dist: None,
        oidc_issuer: None,
        oidc_client_id: None,
        bootstrap_admin_email: "admin@suitrun.local".into(),
        bootstrap_admin_password: "adminadmin".into(),
        ai: Default::default(),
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

fn authed(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(body) = body {
        builder = builder.header("content-type", "application/json");
        builder.body(Body::from(body.to_string())).unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    }
}

fn multipart(kind: &str, filename: &str, content_type: &str, data: &[u8]) -> (String, Vec<u8>) {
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

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    walk(dir, &mut out);
    out
}

async fn harness(pool: &sqlx::PgPool, dir: &Path) -> (Router, String, Uuid, Uuid, Uuid) {
    let state = AppState::new(pool.clone(), test_config(dir));
    auth::bootstrap_admin(&state).await.expect("admin");
    let app = api::router(state);

    let (status, login) = send(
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
    assert_eq!(status, StatusCode::OK, "{login}");
    let token = login["token"].as_str().unwrap().to_string();

    let key = format!("it{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = send(
        &app,
        authed(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"Evidence"}}"#)),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    let (status, folders) = send(
        &app,
        authed(
            "GET",
            &format!("/projects/{project_id}/folders"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders["items"][0]["id"].as_str().unwrap();

    let (status, case) = send(
        &app,
        authed(
            "POST",
            &format!("/projects/{project_id}/cases"),
            &token,
            Some(&format!(
                r#"{{"folder_id":"{folder_id}","title":"Login works"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{case}");
    let case_id = Uuid::parse_str(case["id"].as_str().unwrap()).unwrap();

    let (status, run) = send(
        &app,
        authed(
            "POST",
            &format!("/projects/{project_id}/runs"),
            &token,
            Some(r#"{"name":"ci","include_all":true}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let run_id = run["id"].as_str().unwrap();

    let (status, tests) = send(
        &app,
        authed("GET", &format!("/runs/{run_id}/tests"), &token, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tests}");
    let test_id = Uuid::parse_str(tests["items"][0]["id"].as_str().unwrap()).unwrap();
    let project_uuid = Uuid::parse_str(&project_id).unwrap();
    (app, token, test_id, project_uuid, case_id)
}

db_test!(result_evidence_round_trip, |pool, dir| {
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        versions,
        vec![
            20260101000001,
            20260101000002,
            20260101000003,
            20260101000004,
            20260101000005,
            20260101000006,
            20260101000007,
            20260101000008,
            20260101000009,
            20260101000010,
        ]
    );

    let columns: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT column_name FROM information_schema.columns
        WHERE table_name = 'results'
          AND column_name IN ('error_signature', 'env', 'commit_sha', 'branch', 'attempt', 'raw_failure')
        ORDER BY column_name
        "#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        columns,
        vec![
            "attempt",
            "branch",
            "commit_sha",
            "env",
            "error_signature",
            "raw_failure"
        ]
    );

    let (app, token, test_id, project_id, case_id) = harness(&pool, &dir).await;

    let (status, legacy) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{test_id}/results"),
            &token,
            Some(r#"{"status":"passed","comment":"legacy-only","elapsed_ms":12}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{legacy}");
    assert_eq!(legacy["status"], "passed");
    assert_eq!(legacy["comment"], "legacy-only");
    assert_eq!(legacy["elapsed_ms"], 12);
    assert!(legacy["env"].is_null());
    assert!(legacy["commit_sha"].is_null());
    assert!(legacy["branch"].is_null());
    assert!(legacy["attempt"].is_null());
    assert!(legacy["raw_failure"].is_null());
    assert!(legacy["error_signature"].is_null());
    let legacy_id = legacy["id"].as_str().unwrap();

    let (status, got) = send(
        &app,
        authed("GET", &format!("/results/{legacy_id}"), &token, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["raw_failure"].is_null());

    let (status, blank) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{test_id}/results"),
            &token,
            Some(r#"{"status":"passed","comment":"blank-env","env":"   "}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{blank}");
    assert!(blank["env"].is_null(), "blank env is stored as null");

    let rich_body = r#"{
        "status":"failed",
        "comment":"button missing",
        "elapsed_ms":40,
        "env":"ci",
        "commit_sha":"abc123def",
        "branch":"main",
        "attempt":2,
        "error_signature":"sig-preview",
        "raw_failure":{
            "type":"AssertionError",
            "message":"expected visible",
            "stack":"at login.spec.js:10",
            "stdout":"log line",
            "stderr":"warn"
        }
    }"#;
    let (status, rich) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{test_id}/results"),
            &token,
            Some(rich_body),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rich}");
    assert_eq!(rich["env"], "ci");
    assert_eq!(rich["commit_sha"], "abc123def");
    assert_eq!(rich["branch"], "main");
    assert_eq!(rich["attempt"], 2);
    assert_eq!(rich["error_signature"], "sig-preview");
    assert_eq!(rich["raw_failure"]["type"], "AssertionError");
    assert_eq!(rich["raw_failure"]["message"], "expected visible");
    assert_eq!(rich["raw_failure"]["stack"], "at login.spec.js:10");
    assert_eq!(rich["raw_failure"]["stdout"], "log line");
    assert_eq!(rich["raw_failure"]["stderr"], "warn");
    let result_id = rich["id"].as_str().unwrap().to_string();

    let (status, bad_attempt) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{test_id}/results"),
            &token,
            Some(r#"{"status":"failed","attempt":-1}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_attempt}");

    let bulk = format!(
        r#"{{
            "results":[
                {{
                    "test_id":"{test_id}",
                    "status":"failed",
                    "comment":"bulk-rich",
                    "env":"staging",
                    "commit_sha":"fff",
                    "branch":"release",
                    "attempt":1,
                    "raw_failure":{{"type":"Error","message":"timeout","stack":"at app.js:1"}}
                }},
                {{
                    "test_id":"{test_id}",
                    "status":"passed",
                    "comment":"bulk-old",
                    "elapsed_ms":5
                }},
                {{
                    "test_id":"{test_id}",
                    "status":"failed",
                    "comment":"bulk-bad",
                    "attempt":-3
                }}
            ]
        }}"#
    );
    let run_id: Uuid = sqlx::query_scalar("SELECT run_id FROM tests WHERE id = $1")
        .bind(test_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, bulk_res) = send(
        &app,
        authed(
            "POST",
            &format!("/runs/{run_id}/results/bulk"),
            &token,
            Some(&bulk),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bulk_res}");
    assert_eq!(bulk_res["created"], 2);
    assert_eq!(bulk_res["errors"].as_array().unwrap().len(), 1);
    let created_results = bulk_res["created_results"].as_array().unwrap();
    assert_eq!(created_results.len(), 2);
    assert_eq!(created_results[0]["index"], 0);
    assert_eq!(created_results[1]["index"], 1);
    let id0 = created_results[0]["result_id"].as_str().unwrap();
    let id1 = created_results[1]["result_id"].as_str().unwrap();
    assert_ne!(id0, id1);
    uuid::Uuid::parse_str(id0).unwrap();
    uuid::Uuid::parse_str(id1).unwrap();
    assert!(bulk_res["errors"][0]["error"]
        .as_str()
        .unwrap()
        .contains("attempt"));

    let bulk_env: Option<String> =
        sqlx::query_scalar("SELECT env FROM results WHERE test_id = $1 AND comment = 'bulk-rich'")
            .bind(test_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(bulk_env.as_deref(), Some("staging"));
    let bulk_old_env: Option<String> =
        sqlx::query_scalar("SELECT env FROM results WHERE test_id = $1 AND comment = 'bulk-old'")
            .bind(test_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(bulk_old_env.is_none());
    let bulk_message: Option<String> = sqlx::query_scalar(
        "SELECT raw_failure->>'message' FROM results WHERE test_id = $1 AND comment = 'bulk-rich'",
    )
    .bind(test_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(bulk_message.as_deref(), Some("timeout"));

    let payload = b"trace-bytes";
    let (content_type, body) = multipart("trace", "../trace.zip", "application/zip", payload);
    let upload = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/results/{result_id}/artifacts"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", content_type)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, artifact) = read_json(upload).await;
    assert_eq!(status, StatusCode::CREATED, "{artifact}");
    assert_eq!(artifact["kind"], "trace");
    assert_eq!(artifact["filename"], "trace.zip");
    assert_eq!(artifact["byte_size"], payload.len());
    let mut hasher = Sha256::new();
    hasher.update(payload);
    assert_eq!(artifact["sha256"], hex::encode(hasher.finalize()));
    let artifact_id = artifact["id"].as_str().unwrap();

    let (status, listed) = send(
        &app,
        authed(
            "GET",
            &format!("/results/{result_id}/artifacts"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);

    let download = app
        .clone()
        .oneshot(authed(
            "GET",
            &format!("/results/{result_id}/artifacts/{artifact_id}"),
            &token,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        download.headers().get("content-type").unwrap(),
        "application/zip"
    );
    let (status, bytes) = read_bytes(download).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, payload);

    let stored = files_under(&dir);
    assert_eq!(stored.len(), 1);
    assert_eq!(std::fs::read(&stored[0]).unwrap(), payload);
    assert!(
        !stored[0].to_string_lossy().contains(".."),
        "storage path escaped the attachment dir: {}",
        stored[0].display()
    );

    let (bad_type, bad_body) = multipart("executable", "note.txt", "text/plain", b"nope");
    let rejected = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/results/{result_id}/artifacts"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", bad_type)
                .body(Body::from(bad_body))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, rejected_body) = read_json(rejected).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected_body}");
    assert_eq!(files_under(&dir).len(), 1);

    let (case_type, case_body) = multipart_attachment(
        "case",
        &case_id.to_string(),
        &project_id.to_string(),
        "shot.png",
        b"png",
    );
    let case_upload = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/attachments")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", case_type)
                .body(Body::from(case_body))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, case_file) = read_json(case_upload).await;
    assert_eq!(status, StatusCode::CREATED, "{case_file}");
    let case_attachment_id = case_file["id"].as_str().unwrap();
    let case_download = app
        .clone()
        .oneshot(authed(
            "GET",
            &format!("/attachments/{case_attachment_id}"),
            &token,
            None,
        ))
        .await
        .unwrap();
    let (status, case_bytes) = read_bytes(case_download).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(case_bytes, b"png");

    let (status, _) = send(
        &app,
        authed(
            "DELETE",
            &format!("/results/{result_id}/artifacts/{artifact_id}"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, missing) = send(
        &app,
        authed(
            "GET",
            &format!("/results/{result_id}/artifacts/{artifact_id}"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");

    let bogus = sqlx::query(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key
        )
        VALUES ($1, $2, 'bogus', 'a.bin', 'application/octet-stream', 1, 'abc', 'nope')
        "#,
    )
    .bind(Uuid::parse_str(&result_id).unwrap())
    .bind(project_id)
    .execute(&pool)
    .await;
    assert!(bogus.is_err(), "kind check constraint should reject bogus");
});

fn multipart_attachment(
    owner_type: &str,
    owner_id: &str,
    project_id: &str,
    filename: &str,
    data: &[u8],
) -> (String, Vec<u8>) {
    let boundary = "----suitrunattachment";
    let mut body = Vec::new();
    for (name, value) in [
        ("owner_type", owner_type),
        ("owner_id", owner_id),
        ("project_id", project_id),
    ] {
        body.extend(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .into_bytes(),
        );
    }
    body.extend(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .into_bytes(),
    );
    body.extend_from_slice(data);
    body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

db_test!(
    attachment_upload_rejects_path_traversal_filenames,
    |pool, dir| {
        let (app, token, _test_id, project_id, case_id) = harness(&pool, &dir).await;
        let outside = dir
            .parent()
            .unwrap()
            .join(format!("suitrun-escape-{}", Uuid::new_v4()));
        let _ = std::fs::remove_file(&outside);

        for (raw_name, expected_meta) in [
            ("../../escape.txt", "escape.txt"),
            ("/tmp/absolute.bin", "absolute.bin"),
            ("..%2Fencoded.txt", "2Fencoded.txt"),
        ] {
            let before = files_under(&dir);
            let (content_type, body) = multipart_attachment(
                "case",
                &case_id.to_string(),
                &project_id.to_string(),
                raw_name,
                b"owned",
            );
            let upload = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/attachments")
                        .header("authorization", format!("Bearer {token}"))
                        .header("content-type", content_type)
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            let (status, created) = read_json(upload).await;
            assert_eq!(status, StatusCode::CREATED, "{raw_name}: {created}");
            assert_eq!(created["filename"], expected_meta, "{raw_name}");

            let after = files_under(&dir);
            assert_eq!(after.len(), before.len() + 1, "{raw_name}");
            assert!(!outside.exists(), "{raw_name} wrote outside attachment_dir");

            let id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
            let storage_key: String =
                sqlx::query_scalar("SELECT storage_key FROM attachments WHERE id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            let stored = dir.join(&storage_key);
            assert!(
                stored.starts_with(&dir),
                "{raw_name} escaped attachment dir: {}",
                stored.display()
            );
            assert!(
                !storage_key.contains(".."),
                "{raw_name} kept traversal in storage_key: {storage_key}"
            );
            assert_eq!(std::fs::read(&stored).unwrap(), b"owned");

            let download = app
                .clone()
                .oneshot(authed("GET", &format!("/attachments/{id}"), &token, None))
                .await
                .unwrap();
            let disposition = download
                .headers()
                .get("content-disposition")
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            assert!(
                disposition.contains(expected_meta),
                "{raw_name}: {disposition}"
            );
            assert!(!disposition.contains(".."));
            let (status, bytes) = read_bytes(download).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(bytes, b"owned");
        }
    }
);

db_test!(
    attachment_download_escapes_content_disposition_quotes,
    |pool, dir| {
        let (app, token, _test_id, project_id, case_id) = harness(&pool, &dir).await;
        // Bypass upload sanitization: store a quote-bearing name as metadata only.
        let storage_key = format!("{project_id}/{}", Uuid::new_v4());
        let path = dir.join(&storage_key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"quoted").unwrap();
        let id: Uuid = sqlx::query_scalar(
            r#"
        INSERT INTO attachments (
            owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key
        )
        VALUES ('case', $1, $2, $3, 'text/plain', 6, 'abc', $4)
        RETURNING id
        "#,
        )
        .bind(case_id)
        .bind(project_id)
        .bind("say\"hi.txt")
        .bind(&storage_key)
        .fetch_one(&pool)
        .await
        .unwrap();

        let download = app
            .clone()
            .oneshot(authed("GET", &format!("/attachments/{id}"), &token, None))
            .await
            .unwrap();
        assert_eq!(download.status(), StatusCode::OK);
        let disposition = download
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(disposition, "attachment; filename=\"say_hi.txt\"");
        assert_eq!(disposition.matches('"').count(), 2);
    }
);

db_test!(artifact_upload_above_default_body_limit, |pool, dir| {
    let (app, token, test_id, _project_id, _case_id) = harness(&pool, &dir).await;
    let (status, created) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{test_id}/results"),
            &token,
            Some(r#"{"status":"failed","comment":"big trace"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let result_id = created["id"].as_str().unwrap();

    let payload = vec![b'z'; 3 * 1024 * 1024];
    let (content_type, body) = multipart("log", "runner.log", "text/plain", &payload);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/results/{result_id}/artifacts"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", content_type)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, artifact) = read_json(res).await;
    assert_eq!(status, StatusCode::CREATED, "{artifact}");
    assert_eq!(artifact["byte_size"], payload.len() as i64);
    assert_eq!(artifact["kind"], "log");
});
