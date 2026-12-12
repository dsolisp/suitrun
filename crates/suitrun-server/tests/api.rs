//! Postgres HTTP contracts (#5, #88, #89).
//! Needs `DATABASE_URL` (CI sets it; Compose user can CREATE DATABASE).
//! Run-close → triage enqueue for #89 is covered by
//! `closing_a_run_enqueues_one_triage_job` in `src/jobs.rs`.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use common::{config, create_user_with_role, json, req};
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

async fn create_case(
    app: &Router,
    session: &str,
    project_id: &str,
    folder_id: &str,
    title: &str,
) -> (String, String) {
    let (st, case) = json(
        app,
        req(
            "POST",
            &format!("/projects/{project_id}/cases"),
            Some(session),
            Some(json!({"folder_id": folder_id, "title": title})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{case}");
    (
        case["id"].as_str().unwrap().to_string(),
        case["external_key"].as_str().unwrap().to_string(),
    )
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
    let (case_id, external_key) = create_case(app, session, &project_id, &folder_id, &title).await;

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
    let s2 = seed(&app, &session).await;
    let write = mint(&app, &session, &["results.write"]).await;

    let (st, empty) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/history", s2.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{empty}");
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);
    assert_eq!(empty["pass_rate"], 0.0);
    assert!(empty["p50_elapsed_ms"].is_null(), "{empty}");

    for elapsed in [-2_000_000_000, 2_000_000_000] {
        let (st, row) = json(
            &app,
            req(
                "POST",
                &format!("/tests/{}/results", s2.test_id),
                Some(&write),
                Some(json!({"status": "passed", "elapsed_ms": elapsed})),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{row}");
    }
    let (st, extremes) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/history", s2.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{extremes}");
    assert_eq!(extremes["p50_elapsed_ms"], 0);

    // Oldest → newest: skipped@400, failed@100, passed@300, passed@200, passed@null
    for (status, elapsed, commit) in [
        ("skipped", Some(400), "c0"),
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
    assert_eq!(hist["items"].as_array().unwrap().len(), 5);
    assert_eq!(hist["items"][0]["commit_sha"], "c4");
    assert_eq!(hist["items"][4]["status"], "skipped");
    assert!((hist["pass_rate"].as_f64().unwrap() - 0.6).abs() < 1e-9);
    // elapsed 100,200,300,400 → even-count p50 = 250; s2 extremes stay out
    assert_eq!(hist["p50_elapsed_ms"], 250);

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

    let (st, clamped) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/history?limit=0", s.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{clamped}");
    assert_eq!(clamped["limit"], 1);
    assert_eq!(clamped["items"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn role_permission_matrix(pool: PgPool) {
    let (app, admin_session) = boot(pool.clone()).await;
    let s = seed(&app, &admin_session).await;

    let (_id, lead) =
        create_user_with_role(&app, &pool, "lead@suitrun.local", "role-pass-12", "lead").await;
    let (_id, tester) = create_user_with_role(
        &app,
        &pool,
        "tester@suitrun.local",
        "role-pass-12",
        "tester",
    )
    .await;
    let (_id, viewer) = create_user_with_role(
        &app,
        &pool,
        "viewer@suitrun.local",
        "role-pass-12",
        "viewer",
    )
    .await;
    // Role with reports.view only — no cases.view (non-member of the cases surface).
    sqlx::query(
        r#"
        INSERT INTO roles (name, description, is_system)
        VALUES ('no_cases', 'matrix: no cases.view', false)
        ON CONFLICT (name) DO NOTHING
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO role_permissions (role_id, permission)
        SELECT id, 'reports.view' FROM roles WHERE name = 'no_cases'
        ON CONFLICT DO NOTHING
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_id, no_cases) = create_user_with_role(
        &app,
        &pool,
        "nocases@suitrun.local",
        "role-pass-12",
        "no_cases",
    )
    .await;

    let cases_get = format!("/projects/{}/cases", s.project_id);
    let cases_post = cases_get.clone();
    let case_body = json!({"folder_id": s.folder_id, "title": "role-matrix"});
    let history_get = format!("/cases/{}/history", s.case_id);
    let result_post = format!("/tests/{}/results", s.test_id);
    let result_body = json!({"status": "passed", "elapsed_ms": 10});
    let run_put = format!("/runs/{}", s.run_id);
    let run_body = json!({"name": "renamed-by-role"});
    let report_get = format!("/projects/{}/reports/summary", s.project_id);
    let compare_path = format!("/runs/{}/compare?base={}", s.run_id, s.run_id);
    let admin_users = "/admin/users".to_string();
    let webhooks_get = format!("/projects/{}/webhooks", s.project_id);
    // Minimal cluster so defects/github hits CasesEdit before config checks.
    let cluster_id = attach_cluster(
        &pool,
        &s.run_id,
        &s.project_id,
        &s.case_id,
        &s.test_id,
        false,
    )
    .await;
    let github_defect = format!("/clusters/{cluster_id}/defects/github");
    let gold_export = format!("/projects/{}/triage/gold.jsonl", s.project_id);

    // role, method, path, body, want
    let rows: &[(&str, &str, &str, Option<&Value>, StatusCode)] = &[
        ("admin", "GET", &cases_get, None, StatusCode::OK),
        ("lead", "GET", &cases_get, None, StatusCode::OK),
        ("tester", "GET", &cases_get, None, StatusCode::OK),
        ("viewer", "GET", &cases_get, None, StatusCode::OK),
        // cases.view: gold export
        ("admin", "GET", &gold_export, None, StatusCode::OK),
        ("lead", "GET", &gold_export, None, StatusCode::OK),
        ("tester", "GET", &gold_export, None, StatusCode::OK),
        ("viewer", "GET", &gold_export, None, StatusCode::OK),
        ("no_cases", "GET", &gold_export, None, StatusCode::FORBIDDEN),
        ("tester", "GET", &history_get, None, StatusCode::OK),
        ("viewer", "GET", &history_get, None, StatusCode::OK),
        ("tester", "GET", &compare_path, None, StatusCode::OK),
        ("viewer", "GET", &compare_path, None, StatusCode::OK),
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
        // integrations.manage: admin + lead
        ("admin", "GET", &webhooks_get, None, StatusCode::OK),
        ("lead", "GET", &webhooks_get, None, StatusCode::OK),
        ("tester", "GET", &webhooks_get, None, StatusCode::FORBIDDEN),
        ("viewer", "GET", &webhooks_get, None, StatusCode::FORBIDDEN),
        // cases.edit: admin/lead reach BadRequest (token unset); tester/viewer 403
        (
            "admin",
            "POST",
            &github_defect,
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            "lead",
            "POST",
            &github_defect,
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            "tester",
            "POST",
            &github_defect,
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "viewer",
            "POST",
            &github_defect,
            None,
            StatusCode::FORBIDDEN,
        ),
    ];

    for (role, method, path, body, want) in rows {
        let token = match *role {
            "admin" => &admin_session,
            "lead" => &lead,
            "tester" => &tester,
            "viewer" => &viewer,
            "no_cases" => &no_cases,
            _ => unreachable!(),
        };
        let (st, resp) = json(&app, req(method, path, Some(token), body.cloned())).await;
        assert_eq!(
            st, *want,
            "{role} {method} {path}: want {want}, got {st}: {resp}"
        );
    }
}

async fn create_run_with_cases(
    app: &Router,
    session: &str,
    project_id: &str,
    name: &str,
    case_ids: &[String],
) -> String {
    let (st, run) = json(
        app,
        req(
            "POST",
            &format!("/projects/{project_id}/runs"),
            Some(session),
            Some(json!({"name": name, "case_ids": case_ids})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{run}");
    run["id"].as_str().unwrap().to_string()
}

async fn tests_by_case(
    app: &Router,
    session: &str,
    run_id: &str,
) -> std::collections::HashMap<String, String> {
    let (st, tests) = json(
        app,
        req(
            "GET",
            &format!("/runs/{run_id}/tests?limit=200"),
            Some(session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{tests}");
    tests["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["case_id"].as_str().unwrap().to_string(),
                item["id"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

async fn post_status(app: &Router, token: &str, test_id: &str, status: &str) {
    let (st, row) = json(
        app,
        req(
            "POST",
            &format!("/tests/{test_id}/results"),
            Some(token),
            Some(json!({"status": status})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
}

fn case_ids_in(items: &[Value], bucket: &str) -> Vec<String> {
    let mut ids: Vec<String> = items
        .iter()
        .filter(|i| i["bucket"] == bucket)
        .map(|i| i["case_id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

async fn compare_get(app: &Router, token: &str, head: &str, base: &str, qs: &str) -> Value {
    let (st, body) = json(
        app,
        req(
            "GET",
            &format!("/runs/{head}/compare?base={base}{qs}"),
            Some(token),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    body
}

/// Attach a second `tests` row for the same case (NULL config_id bypasses UNIQUE).
/// Uses a high `position` so `DISTINCT ON (... ORDER BY position ASC, id ASC)` keeps the original.
async fn insert_dup_test(pool: &PgPool, run_id: &str, case_id: &str, status: &str) {
    let run = Uuid::parse_str(run_id).unwrap();
    let case = Uuid::parse_str(case_id).unwrap();
    sqlx::query(
        r#"
        INSERT INTO tests (run_id, case_id, case_version_id, position, latest_status)
        SELECT $1, c.id, v.id, 999, $3
        FROM cases c
        JOIN case_versions v ON v.case_id = c.id AND v.version = c.current_version
        WHERE c.id = $2
        "#,
    )
    .bind(run)
    .bind(case)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
}

async fn attach_cluster(
    pool: &PgPool,
    run_id: &str,
    project_id: &str,
    case_id: &str,
    test_id: &str,
    flaky: bool,
) -> Uuid {
    let run = Uuid::parse_str(run_id).unwrap();
    let project = Uuid::parse_str(project_id).unwrap();
    let case = Uuid::parse_str(case_id).unwrap();
    let test = Uuid::parse_str(test_id).unwrap();
    let result_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO results (test_id, status, comment)
        VALUES ($1, 'failed', '')
        RETURNING id
        "#,
    )
    .bind(test)
    .fetch_one(pool)
    .await
    .unwrap();
    let flake = if flaky {
        json!({"is_flaky_candidate": true, "pass_count": 1, "fail_count": 1})
    } else {
        json!({"is_flaky_candidate": false, "pass_count": 0, "fail_count": 2})
    };
    let cluster_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_clusters (run_id, project_id, signature, size, representative_text, flake_stats)
        VALUES ($1, $2, $3, 1, 'rep', $4)
        RETURNING id
        "#,
    )
    .bind(run)
    .bind(project)
    .bind(format!("sig-{case}"))
    .bind(flake)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO result_cluster_members (cluster_id, result_id) VALUES ($1, $2)")
        .bind(cluster_id)
        .bind(result_id)
        .execute(pool)
        .await
        .unwrap();
    cluster_id
}

#[sqlx::test(migrations = "./migrations")]
async fn compare_runs_buckets_and_isolation(pool: PgPool) {
    let (app, _state, session) = common::boot(pool.clone()).await;
    let write = mint(
        &app,
        &session,
        &["results.write", "runs.write", "cases.read"],
    )
    .await;
    let a = seed(&app, &session).await;

    let (case_fixed, key_fixed) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "fixed-case").await;
    let (case_still, key_still) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "still-case").await;
    let (case_new, key_new) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "new-fail-case").await;
    let (case_skipped, _) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "not-really-fixed",
    )
    .await;
    let (case_head_only, key_head_only) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "head-only-case",
    )
    .await;
    let (case_base_only, key_base_only) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "base-only-case",
    )
    .await;
    let (case_quar, _key_quar_created) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "quar-case").await;

    let base_id = create_run_with_cases(
        &app,
        &session,
        &a.project_id,
        "base",
        &[
            case_fixed.clone(),
            case_still.clone(),
            case_new.clone(),
            case_skipped.clone(),
            case_base_only.clone(),
            case_quar.clone(),
        ],
    )
    .await;
    let head_id = create_run_with_cases(
        &app,
        &session,
        &a.project_id,
        "head",
        &[
            case_fixed.clone(),
            case_still.clone(),
            case_new.clone(),
            case_skipped.clone(),
            case_head_only.clone(),
            case_quar.clone(),
        ],
    )
    .await;

    let base_tests = tests_by_case(&app, &session, &base_id).await;
    let head_tests = tests_by_case(&app, &session, &head_id).await;

    post_status(&app, &write, &base_tests[&case_fixed], "failed").await;
    post_status(&app, &write, &head_tests[&case_fixed], "passed").await;
    post_status(&app, &write, &base_tests[&case_still], "failed").await;
    post_status(&app, &write, &head_tests[&case_still], "failed").await;
    post_status(&app, &write, &base_tests[&case_new], "passed").await;
    post_status(&app, &write, &head_tests[&case_new], "failed").await;
    post_status(&app, &write, &base_tests[&case_skipped], "failed").await;
    post_status(&app, &write, &head_tests[&case_skipped], "skipped").await;
    post_status(&app, &write, &head_tests[&case_head_only], "passed").await;
    post_status(&app, &write, &base_tests[&case_base_only], "passed").await;
    post_status(&app, &write, &base_tests[&case_quar], "passed").await;
    post_status(&app, &write, &head_tests[&case_quar], "quarantined").await;

    // Higher-position duplicates with a *different* status: ASC keeps the real row;
    // DESC would pick these and drop/change the bucket.
    insert_dup_test(&pool, &head_id, &case_new, "passed").await;
    insert_dup_test(&pool, &base_id, &case_fixed, "passed").await;

    // Rename later-created quar so alphabetical key order ≠ creation/heap order.
    let key_quar = "aaa-tiebreak-quar".to_string();
    sqlx::query("UPDATE cases SET external_key = $1 WHERE id = $2")
        .bind(&key_quar)
        .bind(Uuid::parse_str(&case_quar).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        key_quar.as_str() < key_new.as_str(),
        "renamed quar key must sort before new key ({key_new})"
    );

    let diff = compare_get(&app, &session, &head_id, &base_id, "").await;
    assert_eq!(diff["head_run_id"], head_id);
    assert_eq!(diff["base_run_id"], base_id);
    assert_eq!(diff["total"], 6, "{diff}");
    let items = diff["items"].as_array().unwrap();

    let mut newly_keys = [key_quar.clone(), key_new.clone()];
    newly_keys.sort();
    assert_eq!(newly_keys[0], key_quar);
    assert_eq!(newly_keys[1], key_new);
    let expected_order = vec![
        ("newly_failing".to_string(), newly_keys[0].clone()),
        ("newly_failing".to_string(), newly_keys[1].clone()),
        ("still_failing".to_string(), key_still.clone()),
        ("fixed".to_string(), key_fixed.clone()),
        ("only_in_head".to_string(), key_head_only.clone()),
        ("only_in_base".to_string(), key_base_only.clone()),
    ];
    let actual_order: Vec<(String, String)> = items
        .iter()
        .map(|i| {
            (
                i["bucket"].as_str().unwrap().to_string(),
                i["external_key"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(actual_order, expected_order, "{diff}");

    assert_eq!(
        case_ids_in(items, "newly_failing"),
        {
            let mut v = vec![case_new.clone(), case_quar.clone()];
            v.sort();
            v
        },
        "{diff}"
    );
    assert_eq!(
        case_ids_in(items, "fixed"),
        vec![case_fixed.clone()],
        "{diff}"
    );
    assert_eq!(
        case_ids_in(items, "still_failing"),
        vec![case_still.clone()],
        "{diff}"
    );
    assert_eq!(
        case_ids_in(items, "only_in_head"),
        vec![case_head_only.clone()],
        "{diff}"
    );
    assert_eq!(
        case_ids_in(items, "only_in_base"),
        vec![case_base_only.clone()],
        "{diff}"
    );
    assert!(
        items.iter().all(|i| i["case_id"] != case_skipped),
        "failed→skipped must not count as fixed: {diff}"
    );
    let quar_item = items
        .iter()
        .find(|i| i["case_id"] == case_quar)
        .expect("quarantined transition");
    assert_eq!(quar_item["flaky_or_quarantined"], true);

    let identical = compare_get(&app, &session, &head_id, &head_id, "").await;
    let id_items = identical["items"].as_array().unwrap();
    assert_eq!(identical["total"], 3, "{identical}");
    assert_eq!(id_items.len(), 3, "{identical}");
    assert!(
        id_items.iter().all(|i| i["bucket"] == "still_failing"),
        "{identical}"
    );

    let empty_a = create_run_with_cases(&app, &session, &a.project_id, "empty-a", &[]).await;
    let empty_b = create_run_with_cases(&app, &session, &a.project_id, "empty-b", &[]).await;
    let blank = compare_get(&app, &session, &empty_a, &empty_b, "").await;
    assert_eq!(blank["items"].as_array().unwrap().len(), 0, "{blank}");
    assert_eq!(blank["total"], 0);

    let first = compare_get(&app, &session, &head_id, &base_id, "&limit=1&offset=0").await;
    assert_eq!(first["items"].as_array().unwrap().len(), 1, "{first}");
    assert_eq!(first["items"][0]["bucket"], "newly_failing", "{first}");
    assert_eq!(
        first["items"][0]["external_key"].as_str().unwrap(),
        newly_keys[0].as_str(),
        "{first}"
    );
    let second = compare_get(&app, &session, &head_id, &base_id, "&limit=1&offset=1").await;
    assert_eq!(second["items"].as_array().unwrap().len(), 1, "{second}");
    assert_eq!(second["items"][0]["bucket"], "newly_failing", "{second}");
    assert_eq!(
        second["items"][0]["external_key"].as_str().unwrap(),
        newly_keys[1].as_str(),
        "{second}"
    );
    let page = compare_get(&app, &session, &head_id, &base_id, "&limit=2&offset=0").await;
    assert_eq!(page["limit"], 2);
    assert_eq!(page["offset"], 0);
    assert_eq!(page["total"], 6, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 2, "{page}");
    assert_eq!(
        page["items"][0]["external_key"].as_str().unwrap(),
        newly_keys[0].as_str(),
        "{page}"
    );
    assert_eq!(
        page["items"][1]["external_key"].as_str().unwrap(),
        newly_keys[1].as_str(),
        "{page}"
    );
    let page2 = compare_get(&app, &session, &head_id, &base_id, "&limit=2&offset=2").await;
    assert_eq!(page2["offset"], 2);
    assert_eq!(page2["items"].as_array().unwrap().len(), 2, "{page2}");
    assert_eq!(page2["items"][0]["bucket"], "still_failing", "{page2}");
    assert_eq!(page2["items"][1]["bucket"], "fixed", "{page2}");
    let ids1: Vec<_> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["case_id"].as_str().unwrap())
        .collect();
    let ids2: Vec<_> = page2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["case_id"].as_str().unwrap())
        .collect();
    assert!(
        ids1.iter().all(|id| !ids2.contains(id)),
        "{page} vs {page2}"
    );

    let b = seed(&app, &session).await;
    let (st, cross) = json(
        &app,
        req(
            "GET",
            &format!("/runs/{head_id}/compare?base={}", b.run_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{cross}");
    let (st, cross2) = json(
        &app,
        req(
            "GET",
            &format!("/runs/{}/compare?base={head_id}", b.run_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{cross2}");

    let (_id, bound) = common::mint(
        &app,
        &session,
        &["cases.read", "results.write", "runs.write"],
        Some(Uuid::parse_str(&a.project_id).unwrap()),
    )
    .await;
    for path in [
        format!("/runs/{}/compare?base={head_id}", b.run_id),
        format!("/runs/{head_id}/compare?base={}", b.run_id),
    ] {
        let (st, foreign) = json(&app, req("GET", &path, Some(&bound), None)).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path}: {foreign}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn compare_flaky_or_quarantined_flags(pool: PgPool) {
    let (app, _state, session) = common::boot(pool.clone()).await;
    let write = mint(
        &app,
        &session,
        &["results.write", "runs.write", "cases.read"],
    )
    .await;
    let a = seed(&app, &session).await;
    let admin_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("admin@suitrun.local")
        .fetch_one(&pool)
        .await
        .unwrap();

    let (c_base_q, _) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "base-quar-status",
    )
    .await;
    let (c_active, _) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "active-q-row").await;
    let (c_released, _) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "released-q-row",
    )
    .await;
    let (c_expired, _) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "expired-q-row").await;
    let (c_head_flaky, _) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "head-flaky").await;
    let (c_base_flaky, _) =
        create_case(&app, &session, &a.project_id, &a.folder_id, "base-flaky").await;
    let (c_non_flaky, _) = create_case(
        &app,
        &session,
        &a.project_id,
        &a.folder_id,
        "non-flaky-cluster",
    )
    .await;

    let all = [
        c_base_q.clone(),
        c_active.clone(),
        c_released.clone(),
        c_expired.clone(),
        c_head_flaky.clone(),
        c_base_flaky.clone(),
        c_non_flaky.clone(),
    ];
    let base_id = create_run_with_cases(&app, &session, &a.project_id, "base", &all).await;
    let head_id = create_run_with_cases(&app, &session, &a.project_id, "head", &all).await;
    let base_tests = tests_by_case(&app, &session, &base_id).await;
    let head_tests = tests_by_case(&app, &session, &head_id).await;

    // Status-based: base quarantined + head failed → still_failing + flag.
    post_status(&app, &write, &base_tests[&c_base_q], "quarantined").await;
    post_status(&app, &write, &head_tests[&c_base_q], "failed").await;
    // Clean newly_failing rows to attach quarantine / cluster flags.
    for id in [
        &c_active,
        &c_released,
        &c_expired,
        &c_head_flaky,
        &c_base_flaky,
        &c_non_flaky,
    ] {
        post_status(&app, &write, &base_tests[id], "passed").await;
        post_status(&app, &write, &head_tests[id], "failed").await;
    }

    let project = Uuid::parse_str(&a.project_id).unwrap();
    let insert_q = |case: &str, released: bool, expired: bool| {
        let case = Uuid::parse_str(case).unwrap();
        let pool = pool.clone();
        async move {
            sqlx::query(
                r#"
                INSERT INTO result_quarantines
                  (project_id, case_id, signature, reason, owner_id, created_by, expires_at, released_at)
                VALUES ($1, $2, 'sig', 'r', $3, $3,
                        CASE WHEN $4 THEN now() - interval '1 day' ELSE now() + interval '7 days' END,
                        CASE WHEN $5 THEN now() ELSE NULL END)
                "#,
            )
            .bind(project)
            .bind(case)
            .bind(admin_id)
            .bind(expired)
            .bind(released)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    insert_q(&c_active, false, false).await;
    insert_q(&c_released, true, false).await;
    insert_q(&c_expired, false, true).await;

    attach_cluster(
        &pool,
        &head_id,
        &a.project_id,
        &c_head_flaky,
        &head_tests[&c_head_flaky],
        true,
    )
    .await;
    attach_cluster(
        &pool,
        &base_id,
        &a.project_id,
        &c_base_flaky,
        &base_tests[&c_base_flaky],
        true,
    )
    .await;
    attach_cluster(
        &pool,
        &head_id,
        &a.project_id,
        &c_non_flaky,
        &head_tests[&c_non_flaky],
        false,
    )
    .await;

    let diff = compare_get(&app, &session, &head_id, &base_id, "").await;
    let items = diff["items"].as_array().unwrap();
    let flag = |case: &str| {
        items
            .iter()
            .find(|i| i["case_id"] == case)
            .unwrap_or_else(|| panic!("missing {case} in {diff}"))["flaky_or_quarantined"]
            .as_bool()
            .unwrap()
    };
    assert!(flag(&c_base_q), "base quarantined status");
    assert!(flag(&c_active), "active quarantine row");
    assert!(!flag(&c_released), "released quarantine must not flag");
    assert!(!flag(&c_expired), "expired quarantine must not flag");
    assert!(flag(&c_head_flaky), "flaky cluster on head");
    assert!(flag(&c_base_flaky), "flaky cluster on base");
    assert!(!flag(&c_non_flaky), "non-flaky cluster must not flag");
}
