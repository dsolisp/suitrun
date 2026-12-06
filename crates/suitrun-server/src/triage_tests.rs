//! Clustering + flake + redaction + read API.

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
use crate::jobs;
use crate::state::{self, AppState};

fn cfg(dir: &std::path::Path) -> Config {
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

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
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

fn auth(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(body) = body {
        b.header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    }
}

db_test!(
    triage_clusters_flake_redacts_and_is_idempotent,
    |pool, dir| {
        let state = AppState::new(pool.clone(), cfg(&dir));
        auth::bootstrap_admin(&state).await.unwrap();
        let app = api::router().with_state(state);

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
        let token = login["token"].as_str().unwrap();
        let key = format!("t{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, project) = send(
            &app,
            auth(
                "POST",
                "/projects",
                token,
                Some(&format!(r#"{{"key":"{key}","name":"T"}}"#)),
            ),
        )
        .await;
        let pid = project["id"].as_str().unwrap();
        let (_, folders) = send(
            &app,
            auth("GET", &format!("/projects/{pid}/folders"), token, None),
        )
        .await;
        let folder = folders["items"][0]["id"].as_str().unwrap();
        for title in ["flaky", "red"] {
            let (st, _) = send(
                &app,
                auth(
                    "POST",
                    &format!("/projects/{pid}/cases"),
                    token,
                    Some(&format!(r#"{{"folder_id":"{folder}","title":"{title}"}}"#)),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }
        let (_, run) = send(
            &app,
            auth(
                "POST",
                &format!("/projects/{pid}/runs"),
                token,
                Some(r#"{"name":"n","include_all":true}"#),
            ),
        )
        .await;
        let run_id = run["id"].as_str().unwrap();
        let (_, tests) = send(
            &app,
            auth("GET", &format!("/runs/{run_id}/tests"), token, None),
        )
        .await;
        let t0 = tests["items"][0]["id"].as_str().unwrap();
        let t1 = tests["items"][1]["id"].as_str().unwrap();

        let posts = [
            (
                t0,
                json!({"status":"failed","commit_sha":"deadbeef","raw_failure":{"type":"AssertionError","message":"boom at 2024-05-01T12:00:00Z id=550e8400-e29b-41d4-a716-446655440000","stack":"at Foo.bar(Foo.java:42)"}}),
            ),
            (t0, json!({"status":"passed","commit_sha":"deadbeef"})),
            (
                t0,
                json!({"status":"failed","commit_sha":"deadbeef","raw_failure":{"type":"AssertionError","message":"boom at 2025-01-02T08:30:11Z id=11111111-2222-3333-4444-555555555555","stack":"at Foo.bar(Foo.java:7)"}}),
            ),
            (
                t1,
                json!({"status":"failed","commit_sha":"c1","raw_failure":{"type":"Error","message":"always","stack":"at Red.java:1"}}),
            ),
            (
                t1,
                json!({"status":"failed","commit_sha":"c2","raw_failure":{"type":"Error","message":"always","stack":"at Red.java:1"}}),
            ),
            (
                t1,
                json!({"status":"failed","commit_sha":"c3","raw_failure":{"type":"Error","message":"Authorization: Bearer super-secret-token","stack":"API_KEY=shh"}}),
            ),
        ];
        for (tid, body) in posts {
            let (st, res) = send(
                &app,
                auth(
                    "POST",
                    &format!("/tests/{tid}/results"),
                    token,
                    Some(&body.to_string()),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED, "{res}");
            if body["raw_failure"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("Bearer"))
            {
                assert!(!res["raw_failure"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("super-secret-token"));
                assert!(res["error_signature"].as_str().is_some());
            }
        }

        assert_eq!(
            send(
                &app,
                auth(
                    "PUT",
                    &format!("/runs/{run_id}"),
                    token,
                    Some(r#"{"status":"closed"}"#)
                )
            )
            .await
            .0,
            StatusCode::OK
        );
        let http = state::http_client();
        assert_eq!(
            jobs::run_once(&pool, &jobs::WorkerClients::for_tests(http.clone()), 10)
                .await
                .unwrap(),
            1
        );

        let (st, clusters) = send(
            &app,
            auth("GET", &format!("/runs/{run_id}/clusters"), token, None),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{clusters}");
        let arr = clusters["items"].as_array().unwrap();
        assert!(arr.iter().all(|c| c["label_status"] == "pending"));
        let shared = arr.iter().find(|c| c["size"] == 2).expect("shared");
        let (st, detail) = send(
            &app,
            auth(
                "GET",
                &format!("/clusters/{}", shared["id"].as_str().unwrap()),
                token,
                None,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(detail["members"].as_array().unwrap().len(), 2);
        assert_eq!(detail["cluster"]["flake_stats"]["is_flaky_candidate"], true);
        let red = arr
            .iter()
            .find(|c| {
                c["representative_text"]
                    .as_str()
                    .is_some_and(|t| t.contains("always"))
            })
            .unwrap();
        assert_eq!(red["flake_stats"]["consistently_failing"], true);

        assert!(
            jobs::enqueue_triage(&pool, Uuid::parse_str(run_id).unwrap())
                .await
                .unwrap()
                .is_some()
        );
        jobs::run_once(&pool, &jobs::WorkerClients::for_tests(http.clone()), 10)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
            .bind(Uuid::parse_str(run_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, arr.len() as i64);
    }
);
