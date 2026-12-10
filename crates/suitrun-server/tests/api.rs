//! Postgres HTTP contracts (#5, #88, #89).
//! Needs `DATABASE_URL` (CI sets it; Compose user can CREATE DATABASE).

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use common::{config, json, req};
use suitrun::api;
use suitrun::state::AppState;

struct Seed {
    project_id: String,
    folder_id: String,
    case_id: String,
    external_key: String,
    title: String,
    run_id: String,
    test_id: String,
}

async fn boot(pool: PgPool) -> (Router, String) {
    let (app, _state, token) = common::boot(pool).await;
    (app, token)
}

async fn seed(app: &Router, session: &str) -> Seed {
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
    let folder_id = folders["items"][0]["id"].as_str().unwrap().to_string();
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
    let case_id = case["id"].as_str().unwrap().to_string();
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
    Seed {
        project_id,
        folder_id,
        case_id,
        external_key,
        title,
        run_id,
        test_id,
    }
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
    let s = seed(&app, &session).await;
    let write = mint(&app, &session, &["results.write"]).await;
    let read = mint(&app, &session, &["cases.read"]).await;

    let (status, ok) = json(
        &app,
        req(
            "POST",
            &format!("/tests/{}/results", s.test_id),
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
            &format!("/tests/{}/results", s.test_id),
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
    let s = seed(&app, &session).await;
    let token = mint(&app, &session, &["results.write"]).await;

    let body = json!({
        "results": [
            {"case_external_key": s.external_key, "status":"failed", "comment":"by-key", "env":"stg"},
            {"case_title": s.title, "status":"passed", "comment":"by-title"},
            {"case_external_key":"MISSING", "status":"failed"}
        ]
    });
    let uri = format!("/runs/{}/results/bulk", s.run_id);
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

#[sqlx::test(migrations = "./migrations")]
async fn case_history_pass_rate_and_p50(pool: PgPool) {
    let (app, session) = boot(pool).await;
    let s = seed(&app, &session).await;
    let write = mint(&app, &session, &["results.write"]).await;

    // Oldest → newest: failed@100, passed@300, passed@200, passed@null
    for (status, elapsed, commit) in [
        ("failed", Some(100), "c1"),
        ("passed", Some(300), "c2"),
        ("passed", Some(200), "c3"),
        ("passed", None, "c4"),
    ] {
        let mut body = json!({"status": status, "commit_sha": commit});
        if let Some(ms) = elapsed {
            body["elapsed_ms"] = json!(ms);
        }
        let (st, row) = json(
            &app,
            req(
                "POST",
                &format!("/tests/{}/results", s.test_id),
                Some(&write),
                Some(body),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{row}");
    }

    let (st, hist) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/history?limit=10", s.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{hist}");
    assert_eq!(hist["case_id"], s.case_id);
    assert_eq!(hist["items"].as_array().unwrap().len(), 4);
    assert_eq!(hist["items"][0]["commit_sha"], "c4");
    assert_eq!(hist["items"][3]["status"], "failed");
    assert!((hist["pass_rate"].as_f64().unwrap() - 0.75).abs() < 1e-9);
    // elapsed 100,200,300 → p50 = 200
    assert_eq!(hist["p50_elapsed_ms"], 200);

    let (st, window) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/history?limit=2", s.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{window}");
    assert_eq!(window["items"].as_array().unwrap().len(), 2);
    assert!((window["pass_rate"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    assert_eq!(window["p50_elapsed_ms"], 200);
}

async fn login_role(app: &Router, pool: &PgPool, role: &str, email: &str) -> String {
    let role_id = match role {
        "admin" => "00000000-0000-4000-8000-000000000001",
        "lead" => "00000000-0000-4000-8000-000000000002",
        "tester" => "00000000-0000-4000-8000-000000000003",
        "viewer" => "00000000-0000-4000-8000-000000000004",
        other => panic!("unknown role {other}"),
    };
    let pw = suitrun::auth::hash_password("role-pass-12").unwrap();
    sqlx::query(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ($1, $2, $3, $4, 'local')
        "#,
    )
    .bind(email)
    .bind(role)
    .bind(pw)
    .bind(Uuid::parse_str(role_id).unwrap())
    .execute(pool)
    .await
    .unwrap();
    let (st, body) = json(
        app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email": email, "password": "role-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

#[sqlx::test(migrations = "./migrations")]
async fn role_permission_matrix(pool: PgPool) {
    let (app, admin_session) = boot(pool.clone()).await;
    let s = seed(&app, &admin_session).await;

    let lead = login_role(&app, &pool, "lead", "lead@suitrun.local").await;
    let tester = login_role(&app, &pool, "tester", "tester@suitrun.local").await;
    let viewer = login_role(&app, &pool, "viewer", "viewer@suitrun.local").await;

    let cases_get = format!("/projects/{}/cases", s.project_id);
    let cases_post = cases_get.clone();
    let case_body = json!({"folder_id": s.folder_id, "title": "role-matrix"});
    let result_post = format!("/tests/{}/results", s.test_id);
    let result_body = json!({"status": "passed", "elapsed_ms": 10});
    let run_put = format!("/runs/{}", s.run_id);
    let run_body = json!({"name": "renamed-by-role"});
    let report_get = format!("/projects/{}/reports/summary", s.project_id);
    let admin_users = "/admin/users".to_string();

    // role, method, path, body, want
    let rows: &[(&str, &str, &str, Option<&Value>, StatusCode)] = &[
        ("admin", "GET", &cases_get, None, StatusCode::OK),
        ("lead", "GET", &cases_get, None, StatusCode::OK),
        ("tester", "GET", &cases_get, None, StatusCode::OK),
        ("viewer", "GET", &cases_get, None, StatusCode::OK),
        (
            "admin",
            "POST",
            &cases_post,
            Some(&case_body),
            StatusCode::CREATED,
        ),
        (
            "lead",
            "POST",
            &cases_post,
            Some(&case_body),
            StatusCode::CREATED,
        ),
        (
            "tester",
            "POST",
            &cases_post,
            Some(&case_body),
            StatusCode::FORBIDDEN,
        ),
        (
            "viewer",
            "POST",
            &cases_post,
            Some(&case_body),
            StatusCode::FORBIDDEN,
        ),
        (
            "admin",
            "POST",
            &result_post,
            Some(&result_body),
            StatusCode::CREATED,
        ),
        (
            "lead",
            "POST",
            &result_post,
            Some(&result_body),
            StatusCode::CREATED,
        ),
        (
            "tester",
            "POST",
            &result_post,
            Some(&result_body),
            StatusCode::CREATED,
        ),
        (
            "viewer",
            "POST",
            &result_post,
            Some(&result_body),
            StatusCode::FORBIDDEN,
        ),
        ("admin", "PUT", &run_put, Some(&run_body), StatusCode::OK),
        ("lead", "PUT", &run_put, Some(&run_body), StatusCode::OK),
        (
            "tester",
            "PUT",
            &run_put,
            Some(&run_body),
            StatusCode::FORBIDDEN,
        ),
        (
            "viewer",
            "PUT",
            &run_put,
            Some(&run_body),
            StatusCode::FORBIDDEN,
        ),
        ("admin", "GET", &report_get, None, StatusCode::OK),
        ("lead", "GET", &report_get, None, StatusCode::OK),
        ("tester", "GET", &report_get, None, StatusCode::OK),
        ("viewer", "GET", &report_get, None, StatusCode::OK),
        ("admin", "GET", &admin_users, None, StatusCode::OK),
        ("lead", "GET", &admin_users, None, StatusCode::FORBIDDEN),
        ("tester", "GET", &admin_users, None, StatusCode::FORBIDDEN),
        ("viewer", "GET", &admin_users, None, StatusCode::FORBIDDEN),
    ];

    for (role, method, path, body, want) in rows {
        let token = match *role {
            "admin" => &admin_session,
            "lead" => &lead,
            "tester" => &tester,
            "viewer" => &viewer,
            _ => unreachable!(),
        };
        let (st, resp) = json(&app, req(method, path, Some(token), body.cloned())).await;
        assert_eq!(
            st, *want,
            "{role} {method} {path}: want {want}, got {st}: {resp}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn closing_run_enqueues_one_triage_job(pool: PgPool) {
    let (app, session) = boot(pool.clone()).await;
    let s = seed(&app, &session).await;

    let (st, closed) = json(
        &app,
        req(
            "PUT",
            &format!("/runs/{}", s.run_id),
            Some(&session),
            Some(json!({"status": "closed"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{closed}");
    assert_eq!(closed["status"], "closed");

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'triage' AND payload->>'run_id' = $1",
    )
    .bind(&s.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "close must enqueue exactly one triage job");

    let (st, again) = json(
        &app,
        req(
            "PUT",
            &format!("/runs/{}", s.run_id),
            Some(&session),
            Some(json!({"status": "closed"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{again}");
    let count2: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE kind = 'triage' AND payload->>'run_id' = $1",
    )
    .bind(&s.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        count2, 1,
        "second close must not enqueue another triage job"
    );
}
