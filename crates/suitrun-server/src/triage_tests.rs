//! Integration tests for clustering, flake stats, redaction, and triage API.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::config::Config;
use crate::jobs::{self, JobHandlers};
use crate::state::AppState;

fn test_config(dir: &std::path::Path) -> Config {
    Config {
        database_url: "postgres://unused".into(),
        bind_addr: "127.0.0.1:0".into(),
        jwt_secret: "test-secret".into(),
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

async fn read_json(res: axum::response::Response) -> (StatusCode, Value) {
    let status = res.status();
    let bytes = BodyExt::collect(res.into_body())
        .await
        .expect("body")
        .to_bytes();
    if bytes.is_empty() {
        return (status, Value::Null);
    }
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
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

async fn login(app: &Router) -> String {
    let (status, login) = send(
        app,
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
    login["token"].as_str().unwrap().to_string()
}

async fn seed_project_run(
    app: &Router,
    token: &str,
    case_titles: &[&str],
) -> (Uuid, Uuid, Vec<Uuid>) {
    let key = format!("t{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, project) = send(
        app,
        authed(
            "POST",
            "/projects",
            token,
            Some(&format!(r#"{{"key":"{key}","name":"Triage"}}"#)),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = Uuid::parse_str(project["id"].as_str().unwrap()).unwrap();

    let (status, folders) = send(
        app,
        authed(
            "GET",
            &format!("/projects/{project_id}/folders"),
            token,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    let folder_id = folders[0]["id"].as_str().unwrap();

    for title in case_titles {
        let (status, case) = send(
            app,
            authed(
                "POST",
                &format!("/projects/{project_id}/cases"),
                token,
                Some(&format!(
                    r#"{{"folder_id":"{folder_id}","title":"{title}"}}"#
                )),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{case}");
    }

    let (status, run) = send(
        app,
        authed(
            "POST",
            &format!("/projects/{project_id}/runs"),
            token,
            Some(r#"{"name":"nightly","include_all":true}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let run_id = Uuid::parse_str(run["id"].as_str().unwrap()).unwrap();

    let (status, tests) = send(
        app,
        authed("GET", &format!("/runs/{run_id}/tests"), token, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tests}");
    // Tests are ordered by position; cases were created in case_titles order.
    let test_ids: Vec<Uuid> = tests
        .as_array()
        .unwrap()
        .iter()
        .map(|t| Uuid::parse_str(t["id"].as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(test_ids.len(), case_titles.len());
    (project_id, run_id, test_ids)
}

db_test!(triage_clusters_failures_idempotently_and_exposes_api, |pool, dir| {
    let state = AppState::new(pool.clone(), test_config(&dir));
    auth::bootstrap_admin(&state).await.expect("admin");
    let app = api::router().with_state(state);
    let token = login(&app).await;
    let (_project_id, run_id, test_ids) =
        seed_project_run(&app, &token, &["login", "checkout"]).await;

    let shared_stack_a = r#"AssertionError: boom at 2024-05-01T12:00:00Z id=550e8400-e29b-41d4-a716-446655440000
at com.example.Foo.bar(Foo.java:42)
at com.example.Foo.baz(Foo.java:99)"#;
    let shared_stack_b = r#"AssertionError: boom at 2025-01-02T08:30:11.123+00:00 id=11111111-2222-3333-4444-555555555555
at com.example.Foo.bar(Foo.java:7)
at com.example.Foo.baz(Foo.java:3)"#;
    let other_stack = r#"NullPointerException: user was null
at com.example.UserService.load(UserService.java:10)"#;

    for (test_id, stack, ty, message) in [
        (
            test_ids[0],
            shared_stack_a,
            "AssertionError",
            "boom at 2024-05-01T12:00:00Z id=550e8400-e29b-41d4-a716-446655440000",
        ),
        (
            test_ids[0],
            shared_stack_b,
            "AssertionError",
            "boom at 2025-01-02T08:30:11.123+00:00 id=11111111-2222-3333-4444-555555555555",
        ),
        (
            test_ids[1],
            other_stack,
            "NullPointerException",
            "user was null",
        ),
    ] {
        let body = json!({
            "status": "failed",
            "comment": message,
            "raw_failure": {
                "type": ty,
                "message": message,
                "stack": stack
            },
            "commit_sha": "abc123",
            "attempt": 1
        });
        let (status, result) = send(
            &app,
            authed(
                "POST",
                &format!("/tests/{test_id}/results"),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{result}");
        assert!(
            result["error_signature"].as_str().is_some(),
            "ingest should fill error_signature: {result}"
        );
    }

    let secret_body = json!({
        "status": "failed",
        "comment": "secret",
        "raw_failure": {
            "type": "Error",
            "message": "Authorization: Bearer super-secret-token",
            "stack": "API_KEY=shh-dont-store"
        },
        "commit_sha": "abc123"
    });
    let (status, secret_result) = send(
        &app,
        authed(
            "POST",
            &format!("/tests/{}/results", test_ids[1]),
            &token,
            Some(&secret_body.to_string()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{secret_result}");
    let raw = &secret_result["raw_failure"];
    assert!(!raw["message"].as_str().unwrap().contains("super-secret-token"));
    assert!(!raw["stack"].as_str().unwrap().contains("shh-dont-store"));
    assert!(raw["message"].as_str().unwrap().contains("[REDACTED]"));

    let (status, closed) = send(
        &app,
        authed(
            "PUT",
            &format!("/runs/{run_id}"),
            &token,
            Some(r#"{"status":"closed"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");

    let n = jobs::run_once(&pool, &JobHandlers::production(), 10)
        .await
        .unwrap();
    assert_eq!(n, 1);

    let clusters: i64 =
        sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(clusters, 3);

    let (status, listed) = send(
        &app,
        authed("GET", &format!("/runs/{run_id}/clusters"), &token, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let arr = listed.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    let shared = arr
        .iter()
        .find(|c| c["size"].as_i64() == Some(2))
        .expect("shared cluster");
    assert_eq!(shared["size"], 2);
    let cluster_id = shared["id"].as_str().unwrap().to_string();
    let (status, detail) = send(
        &app,
        authed("GET", &format!("/clusters/{cluster_id}"), &token, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["members"].as_array().unwrap().len(), 2);
    assert!(detail["cluster"]["flake_stats"].is_object());

    let job = jobs::enqueue_triage(&pool, run_id).await.unwrap();
    assert!(job.is_some());
    jobs::run_once(&pool, &JobHandlers::production(), 10)
        .await
        .unwrap();
    let clusters_again: i64 =
        sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(clusters_again, 3);
});

db_test!(flake_marks_same_commit_mix_and_not_always_red, |pool, dir| {
    let state = AppState::new(pool.clone(), test_config(&dir));
    auth::bootstrap_admin(&state).await.expect("admin");
    let app = api::router().with_state(state);
    let token = login(&app).await;
    let (_project_id, run_id, test_ids) =
        seed_project_run(&app, &token, &["flaky_case", "always_red"]).await;

    for (status_str, commit) in [("passed", "deadbeef"), ("failed", "deadbeef")] {
        let body = if status_str == "failed" {
            json!({
                "status": "failed",
                "comment": "sometimes",
                "commit_sha": commit,
                "raw_failure": {"type":"Error","message":"sometimes","stack":"at Flaky.java:1"}
            })
        } else {
            json!({
                "status": "passed",
                "comment": "",
                "commit_sha": commit
            })
        };
        let (code, res) = send(
            &app,
            authed(
                "POST",
                &format!("/tests/{}/results", test_ids[0]),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(code, StatusCode::CREATED, "{res}");
    }

    for commit in ["c1", "c2", "c3"] {
        let body = json!({
            "status": "failed",
            "comment": "always",
            "commit_sha": commit,
            "raw_failure": {"type":"Error","message":"always","stack":"at Red.java:1"}
        });
        let (code, res) = send(
            &app,
            authed(
                "POST",
                &format!("/tests/{}/results", test_ids[1]),
                &token,
                Some(&body.to_string()),
            ),
        )
        .await;
        assert_eq!(code, StatusCode::CREATED, "{res}");
    }

    let (status, closed) = send(
        &app,
        authed(
            "PUT",
            &format!("/runs/{run_id}"),
            &token,
            Some(r#"{"status":"closed"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    jobs::run_once(&pool, &JobHandlers::production(), 10)
        .await
        .unwrap();

    let rows: Vec<(String, Value)> = sqlx::query_as(
        r#"
        SELECT c.representative_text, c.flake_stats
        FROM result_clusters c
        WHERE c.run_id = $1
        "#,
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!rows.is_empty(), "{rows:?}");

    let flaky = rows.iter().find(|(text, _)| text.contains("sometimes"));
    let red = rows.iter().find(|(text, _)| text.contains("always"));
    assert!(flaky.is_some(), "{rows:?}");
    assert!(red.is_some(), "{rows:?}");
    let flaky_stats = &flaky.unwrap().1;
    assert_eq!(flaky_stats["is_flaky_candidate"], true);
    assert_eq!(flaky_stats["same_commit_pass_fail"], true);
    let red_stats = &red.unwrap().1;
    assert_eq!(red_stats["consistently_failing"], true);
    assert_eq!(red_stats["is_flaky_candidate"], false);
});
