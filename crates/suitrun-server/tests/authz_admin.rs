//! Project-scoped API tokens (#85) and admin/OIDC allowlist (#87).
//! Table probes assert exact 403 for bound tokens and non-403 for unbound.

mod common;

use std::collections::HashSet;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use common::{boot, boot_with, config, create_project, json, mint, req};
use suitrun::api::{router_path_templates, router_route_methods};
use suitrun::auth::hash_token;
use suitrun::config::AiConfig;

struct ProjectGraph {
    project_id: Uuid,
    folder_id: Uuid,
    case_id: Uuid,
    shared_id: Uuid,
    run_id: Uuid,
    test_id: Uuid,
    result_id: Uuid,
    artifact_id: Uuid,
    attachment_id: Uuid,
    cluster_id: Uuid,
    plan_id: Uuid,
    group_id: Uuid,
    milestone_id: Uuid,
    requirement_id: Uuid,
    webhook_id: Uuid,
}

async fn seed_project_graph(
    app: &axum::Router,
    state: &suitrun::state::AppState,
    session: &str,
    project_id: Uuid,
) -> ProjectGraph {
    let pid = project_id;
    let (st, folders) = json(
        app,
        req(
            "GET",
            &format!("/projects/{pid}/folders"),
            Some(session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{folders}");
    let folder_id = Uuid::parse_str(folders["items"][0]["id"].as_str().unwrap()).unwrap();

    let (st, case) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/cases"),
            Some(session),
            Some(json!({"title": "authz-case", "folder_id": folder_id})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{case}");
    let case_id = Uuid::parse_str(case["id"].as_str().unwrap()).unwrap();

    let (st, shared) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/shared-steps"),
            Some(session),
            Some(json!({"name": "ss"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{shared}");
    let shared_id = Uuid::parse_str(shared["id"].as_str().unwrap()).unwrap();

    let (st, run) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/runs"),
            Some(session),
            Some(json!({"name": "r1", "include_all": true})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{run}");
    let run_id = Uuid::parse_str(run["id"].as_str().unwrap()).unwrap();

    let (st, tests) = json(
        app,
        req("GET", &format!("/runs/{run_id}/tests"), Some(session), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{tests}");
    let test_id = Uuid::parse_str(tests["items"][0]["id"].as_str().unwrap()).unwrap();

    let (st, result) = json(
        app,
        req(
            "POST",
            &format!("/tests/{test_id}/results"),
            Some(session),
            Some(json!({
                "status": "failed",
                "env": "ci",
                "commit_sha": "abc",
                "branch": "main",
                "attempt": 1,
                "raw_failure": {"type": "E", "message": "boom"}
            })),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{result}");
    let result_id = Uuid::parse_str(result["id"].as_str().unwrap()).unwrap();

    // Close run + triage so a cluster exists.
    let (st, _) = json(
        app,
        req(
            "PUT",
            &format!("/runs/{run_id}"),
            Some(session),
            Some(json!({"status": "closed"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    suitrun::triage::triage_run(&state.db, run_id)
        .await
        .unwrap();
    let cluster_id: Uuid =
        sqlx::query_scalar("SELECT id FROM result_clusters WHERE run_id = $1 LIMIT 1")
            .bind(run_id)
            .fetch_one(&state.db)
            .await
            .unwrap();

    let artifact_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key
        ) VALUES ($1, $2, 'log', 'x.txt', 'text/plain', 1, '00', $3)
        RETURNING id
        "#,
    )
    .bind(result_id)
    .bind(pid)
    .bind(format!("{pid}/{}", Uuid::new_v4()))
    .fetch_one(&state.db)
    .await
    .unwrap();

    let attachment_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO attachments (
            owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key
        ) VALUES ('case', $1, $2, 'a.bin', 'application/octet-stream', 1, '00', $3)
        RETURNING id
        "#,
    )
    .bind(case_id)
    .bind(pid)
    .bind(format!("{pid}/{}", Uuid::new_v4()))
    .fetch_one(&state.db)
    .await
    .unwrap();

    let tag = Uuid::new_v4();
    let (st, plan) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/plans"),
            Some(session),
            Some(json!({"name": format!("p-{tag}"), "milestone_id": null})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{plan}");
    let plan_id = Uuid::parse_str(plan["id"].as_str().unwrap()).unwrap();

    let (st, group) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/configuration-groups"),
            Some(session),
            Some(json!({"name": format!("g-{tag}")})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{group}");
    let group_id = Uuid::parse_str(group["id"].as_str().unwrap()).unwrap();

    let (st, milestone) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/milestones"),
            Some(session),
            Some(json!({"name": format!("m-{tag}"), "parent_id": null})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{milestone}");
    let milestone_id = Uuid::parse_str(milestone["id"].as_str().unwrap()).unwrap();

    let (st, req_row) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/requirements"),
            Some(session),
            Some(json!({
                "external_key": format!("REQ-{tag}"),
                "title": "req",
                "parent_id": null
            })),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{req_row}");
    let requirement_id = Uuid::parse_str(req_row["id"].as_str().unwrap()).unwrap();

    let (st, hook) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/webhooks"),
            Some(session),
            Some(json!({"url": "https://example.com/hook", "events": ["run.updated"]})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{hook}");
    let webhook_id = Uuid::parse_str(hook["id"].as_str().unwrap()).unwrap();

    ProjectGraph {
        project_id: pid,
        folder_id,
        case_id,
        shared_id,
        run_id,
        test_id,
        result_id,
        artifact_id,
        attachment_id,
        cluster_id,
        plan_id,
        group_id,
        milestone_id,
        requirement_id,
        webhook_id,
    }
}

fn fill(tmpl: &str, g: &ProjectGraph) -> String {
    tmpl.replace("{project_id}", &g.project_id.to_string())
        .replace("{group_id}", &g.group_id.to_string())
        .replace("{artifact_id}", &g.artifact_id.to_string())
        .replace("{id}", &id_for(tmpl, g).to_string())
}

fn id_for(tmpl: &str, g: &ProjectGraph) -> Uuid {
    if tmpl.starts_with("/folders/") {
        g.folder_id
    } else if tmpl.starts_with("/cases/") {
        g.case_id
    } else if tmpl.starts_with("/shared-steps/") {
        g.shared_id
    } else if tmpl.starts_with("/runs/") {
        g.run_id
    } else if tmpl.starts_with("/tests/") {
        g.test_id
    } else if tmpl.starts_with("/results/") {
        g.result_id
    } else if tmpl.starts_with("/attachments/") {
        g.attachment_id
    } else if tmpl.starts_with("/clusters/") {
        g.cluster_id
    } else if tmpl.starts_with("/plans/") {
        g.plan_id
    } else if tmpl.starts_with("/milestones/") {
        g.milestone_id
    } else if tmpl.starts_with("/requirements/") {
        g.requirement_id
    } else if tmpl.starts_with("/webhooks/") {
        g.webhook_id
    } else {
        g.project_id
    }
}

/// Explicit skips: auth/OIDC/health, self-scoped token routes, and OIDC status
/// helpers without project-entity IDs.
const SKIP: &[&str] = &[
    "/health",
    "/auth/login",
    "/auth/oidc/login",
    "/auth/oidc/callback",
    "/auth/me",
    "/auth/tokens",
    "/auth/tokens/{id}",
    "/integrations/oidc",
];

/// Minimal valid bodies for the foreign-project 403 probe. Body FKs must belong to
/// the same project as the path (`own`); cross-project FK cases are asserted separately.
fn methods_and_body(
    tmpl: &str,
    own: &ProjectGraph,
    actor_id: Uuid,
) -> Vec<(&'static str, Option<Value>)> {
    match tmpl {
        "/projects" => vec![
            ("GET", None),
            ("POST", Some(json!({"key": "nope", "name": "nope"}))),
        ],
        // Skip DELETE: wiping project B would starve later template seeds.
        "/projects/{id}" => vec![
            ("GET", None),
            ("PUT", Some(json!({"name": "x", "description": ""}))),
        ],
        "/projects/{project_id}/folders" => vec![
            ("GET", None),
            ("POST", Some(json!({"name": "f", "parent_id": null}))),
        ],
        "/folders/{id}" => vec![("PUT", Some(json!({"name": "f2"})))],
        "/projects/{project_id}/cases" => vec![
            ("GET", None),
            (
                "POST",
                Some(json!({"title": "c", "folder_id": own.folder_id})),
            ),
        ],
        "/cases/{id}" => vec![
            ("GET", None),
            (
                "PUT",
                Some(json!({"title": "c2", "folder_id": own.folder_id})),
            ),
        ],
        "/cases/{id}/versions" => vec![
            ("GET", None),
            ("POST", Some(json!({"summary": "s", "preconditions": ""}))),
        ],
        "/cases/{id}/steps" => vec![
            ("GET", None),
            ("PUT", Some(json!([{"action": "a", "expected": "e"}]))),
        ],
        "/projects/{project_id}/shared-steps" => {
            vec![("GET", None), ("POST", Some(json!({"name": "ss2"})))]
        }
        "/shared-steps/{id}" => vec![("GET", None), ("PUT", Some(json!({"name": "ss3"})))],
        "/projects/{project_id}/runs" => vec![
            ("GET", None),
            (
                "POST",
                Some(json!({
                    "name": "rx",
                    "include_all": true,
                    "plan_id": own.plan_id,
                    "milestone_id": own.milestone_id
                })),
            ),
        ],
        "/runs/{id}" => vec![("GET", None), ("PUT", Some(json!({"name": "renamed"})))],
        "/runs/{id}/events" => vec![("GET", None)],
        "/runs/{id}/tests" => vec![("GET", None)],
        "/runs/{id}/clusters" => vec![("GET", None)],
        "/clusters/{id}" => vec![("GET", None)],
        "/clusters/{id}/similar" => vec![("GET", None)],
        "/clusters/{id}/override" => {
            vec![("POST", Some(json!({"label": "flaky", "rationale": "x"})))]
        }
        "/clusters/{id}/defects" => vec![(
            "POST",
            Some(json!({"url": "https://example.com/d", "title": "d"})),
        )],
        "/clusters/{id}/quarantine" => vec![(
            "POST",
            Some(json!({
                "reason": "flake",
                "expires_at": "2099-01-01T00:00:00Z",
                "owner_id": actor_id
            })),
        )],
        "/tests/{id}/results" => vec![("POST", Some(json!({"status": "passed"})))],
        "/runs/{id}/results/bulk" => vec![(
            "POST",
            Some(json!({"results": [{"case_title": "authz-case", "status": "passed"}]})),
        )],
        "/results/{id}" => vec![("GET", None)],
        // POST is multipart — probed in the table-test special case.
        "/results/{id}/artifacts" => vec![("GET", None), ("POST", None)],
        "/results/{id}/artifacts/{artifact_id}" => vec![("GET", None)],
        "/results/{id}/visual/override" => {
            vec![("POST", Some(json!({"verdict": "noise", "rationale": "x"})))]
        }
        "/projects/{project_id}/plans" => vec![
            ("GET", None),
            (
                "POST",
                Some(json!({"name": "p", "milestone_id": own.milestone_id})),
            ),
        ],
        "/plans/{id}" => vec![
            ("GET", None),
            (
                "PUT",
                Some(json!({
                    "name": "p2",
                    "description": "",
                    "milestone_id": own.milestone_id
                })),
            ),
        ],
        "/projects/{project_id}/configuration-groups" => {
            vec![("GET", None), ("POST", Some(json!({"name": "cg"})))]
        }
        "/configuration-groups/{group_id}/configurations" => {
            vec![("GET", None), ("POST", Some(json!({"name": "cfg"})))]
        }
        "/projects/{project_id}/milestones" => vec![
            ("GET", None),
            ("POST", Some(json!({"name": "m", "parent_id": null}))),
        ],
        "/milestones/{id}" => vec![
            ("GET", None),
            (
                "PUT",
                Some(json!({"name": "m2", "description": "", "parent_id": null})),
            ),
        ],
        "/projects/{project_id}/requirements" => vec![
            ("GET", None),
            (
                "POST",
                Some(json!({
                    "external_key": format!("R-{}", Uuid::new_v4()),
                    "title": "t",
                    "parent_id": null
                })),
            ),
        ],
        "/requirements/{id}" => vec![
            ("GET", None),
            (
                "PUT",
                Some(json!({
                    "external_key": format!("R-{}", Uuid::new_v4()),
                    "title": "t2",
                    "description": "",
                    "parent_id": null
                })),
            ),
        ],
        "/requirements/{id}/cases" => vec![("POST", Some(json!({"case_ids": [own.case_id]})))],
        "/attachments" => vec![("POST", None)], // multipart probed separately
        "/attachments/{id}" => vec![("GET", None)],
        "/projects/{project_id}/reports/summary" => vec![("GET", None)],
        "/runs/{id}/reports/summary" => vec![("GET", None)],
        "/search" => vec![("GET", None)],
        "/projects/{project_id}/webhooks" => vec![
            ("GET", None),
            (
                "POST",
                Some(json!({"url": "https://example.com/h2", "events": ["run.updated"]})),
            ),
        ],
        "/webhooks/{id}" => vec![(
            "PUT",
            Some(json!({"url": "https://example.com/h3", "events": ["run.updated"]})),
        )],
        "/webhooks/{id}/ping" => vec![("POST", None)],
        "/admin/users" => vec![("GET", None)],
        "/admin/users/{id}" => vec![("PATCH", Some(json!({"is_active": true})))],
        "/imports/testlink-xml" | "/imports/testrail-csv" => vec![(
            "POST",
            Some(json!({
                "project_id": own.project_id,
                "folder_id": own.folder_id,
                "content": ""
            })),
        )],
        "/ai/draft-case" => vec![(
            "POST",
            Some(json!({
                "title": "x",
                "context": "",
                "requirement_id": own.requirement_id
            })),
        )],
        "/projects/{project_id}/recommend" => {
            vec![("POST", Some(json!({"changed_files": ["a.rs"]})))]
        }
        _ => vec![("GET", None)],
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_token_table_exact_403_on_foreign_routes(pool: PgPool) {
    // AI on so /ai/draft-case reaches require_owned (AI-off returns 503 first).
    // Point at a closed port with a 1s timeout — never call a real model.
    let mut cfg = config();
    cfg.ai = AiConfig {
        enabled: true,
        base_url: "http://127.0.0.1:1/v1".into(),
        timeout: Duration::from_secs(1),
        ..AiConfig::default()
    };
    let (app, state, session) = boot_with(pool, cfg).await;
    let a = create_project(&app, &session, "boundA").await;
    let b = create_project(&app, &session, "boundB").await;
    let graph_a = seed_project_graph(&app, &state, &session, a).await;
    let graph_b = seed_project_graph(&app, &state, &session, b).await;
    let (_id, bound) = mint(&app, &session, &["admin"], Some(a)).await;
    let (_id, unbound) = mint(&app, &session, &["admin"], None).await;
    let (st, me) = json(&app, req("GET", "/auth/me", Some(&session), None)).await;
    assert_eq!(st, StatusCode::OK, "{me}");
    let actor_id = Uuid::parse_str(me["id"].as_str().unwrap()).unwrap();

    let mut probed: HashSet<(&str, &str)> = HashSet::new();
    for tmpl in router_path_templates() {
        if SKIP.contains(tmpl) {
            continue;
        }

        if *tmpl == "/search" {
            probed.insert((tmpl, "GET"));
            let (st, body) = json(
                &app,
                req(
                    "GET",
                    &format!("/search?q=authz-case&project_id={b}"),
                    Some(&bound),
                    None,
                ),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "search other: {body}");
            let (st, body) =
                json(&app, req("GET", "/search?q=authz-case", Some(&bound), None)).await;
            assert_eq!(st, StatusCode::OK, "{body}");
            let items = body["items"].as_array().unwrap();
            assert!(!items.is_empty(), "expected seeded case in A: {body}");
            assert!(items.iter().all(|i| i["project_id"] == a.to_string()));
            continue;
        }

        if *tmpl == "/projects" {
            probed.insert((tmpl, "GET"));
            probed.insert((tmpl, "POST"));
            let (st, body) = json(&app, req("GET", "/projects", Some(&bound), None)).await;
            assert_eq!(st, StatusCode::OK, "{body}");
            let ids: Vec<&str> = body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, vec![a.to_string().as_str()]);
            let (st, body) = json(
                &app,
                req(
                    "POST",
                    "/projects",
                    Some(&bound),
                    Some(json!({"key": "x", "name": "x"})),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
            continue;
        }

        if *tmpl == "/results/{id}/artifacts" {
            probed.insert((tmpl, "GET"));
            probed.insert((tmpl, "POST"));
            let path = format!("/results/{}/artifacts", graph_b.result_id);
            let (st, body) = json(&app, req("GET", &path, Some(&bound), None)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "list foreign artifacts: {body}");
            let (st_u, resp_u) = json(&app, req("GET", &path, Some(&unbound), None)).await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound list artifacts unexpectedly forbidden: {resp_u}"
            );
            let boundary = "----artifact";
            let body = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nlog\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nx\r\n\
                 --{boundary}--\r\n"
            );
            let post = |token: &str| {
                Request::builder()
                    .method("POST")
                    .uri(&path)
                    .header("authorization", format!("Bearer {token}"))
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body.clone()))
                    .unwrap()
            };
            let (st, resp) = json(&app, post(&bound)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "upload foreign artifact: {resp}");
            let (st_u, resp_u) = json(&app, post(&unbound)).await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound artifact upload unexpectedly forbidden: {resp_u}"
            );
            continue;
        }

        if *tmpl == "/attachments" {
            probed.insert((tmpl, "POST"));
            let multipart = |owner_type: &str, owner_id: Uuid, project_id: Uuid| {
                let boundary = "----authz";
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"owner_type\"\r\n\r\n{owner_type}\r\n\
                     --{boundary}\r\nContent-Disposition: form-data; name=\"owner_id\"\r\n\r\n{owner_id}\r\n\
                     --{boundary}\r\nContent-Disposition: form-data; name=\"project_id\"\r\n\r\n{project_id}\r\n\
                     --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nx\r\n\
                     --{boundary}--\r\n"
                )
            };
            let post = |token: &str, body: String| {
                Request::builder()
                    .method("POST")
                    .uri("/attachments")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "multipart/form-data; boundary=----authz")
                    .body(Body::from(body))
                    .unwrap()
            };
            // Owner from B under project A → 400 (FK scope).
            let (st, resp) = json(&app, post(&bound, multipart("case", graph_b.case_id, a))).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "foreign owner_id: {resp}");
            // Whole upload into project B → 403 for bound-A, not 403 for unbound.
            let (st, resp) = json(&app, post(&bound, multipart("case", graph_b.case_id, b))).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "foreign project_id: {resp}");
            let (st_u, resp_u) =
                json(&app, post(&unbound, multipart("case", graph_b.case_id, b))).await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound attachment unexpectedly forbidden: {resp_u}"
            );
            continue;
        }

        if *tmpl == "/ai/draft-case" {
            probed.insert((tmpl, "POST"));
            let (st, body) = json(
                &app,
                req(
                    "POST",
                    tmpl,
                    Some(&bound),
                    Some(json!({
                        "title": "x",
                        "context": "",
                        "requirement_id": graph_b.requirement_id
                    })),
                ),
            )
            .await;
            assert_eq!(
                st,
                StatusCode::FORBIDDEN,
                "draft foreign requirement: {body}"
            );
            let (st_u, resp_u) = json(
                &app,
                req(
                    "POST",
                    tmpl,
                    Some(&unbound),
                    Some(json!({
                        "title": "x",
                        "context": "",
                        "requirement_id": graph_b.requirement_id
                    })),
                ),
            )
            .await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound draft unexpectedly forbidden: {resp_u}"
            );
            continue;
        }

        if *tmpl == "/admin/users" {
            probed.insert((tmpl, "GET"));
            let (st, body) = json(&app, req("GET", tmpl, Some(&bound), None)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
            let (st_u, _) = json(&app, req("GET", tmpl, Some(&unbound), None)).await;
            assert_ne!(st_u, StatusCode::FORBIDDEN);
            continue;
        }

        if *tmpl == "/admin/users/{id}" {
            probed.insert((tmpl, "PATCH"));
            let path = format!("/admin/users/{actor_id}");
            let patch = Some(json!({"is_active": true}));
            let (st, body) = json(&app, req("PATCH", &path, Some(&bound), patch.clone())).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "bound admin PATCH: {body}");
            let (st_u, resp_u) = json(&app, req("PATCH", &path, Some(&unbound), patch)).await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound admin PATCH unexpectedly forbidden: {resp_u}"
            );
            continue;
        }

        if *tmpl == "/imports/testlink-xml" || *tmpl == "/imports/testrail-csv" {
            probed.insert((tmpl, "POST"));
            let (st, body) = json(
                &app,
                req(
                    "POST",
                    tmpl,
                    Some(&bound),
                    Some(json!({
                        "project_id": b,
                        "folder_id": graph_b.folder_id,
                        "content": "<?xml version=\"1.0\"?><testsuite></testsuite>"
                    })),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "import foreign project: {body}");
            let (st_u, resp_u) = json(
                &app,
                req(
                    "POST",
                    tmpl,
                    Some(&unbound),
                    Some(json!({
                        "project_id": b,
                        "folder_id": graph_b.folder_id,
                        "content": "<?xml version=\"1.0\"?><testsuite></testsuite>"
                    })),
                ),
            )
            .await;
            assert_ne!(
                st_u,
                StatusCode::FORBIDDEN,
                "unbound import unexpectedly forbidden: {resp_u}"
            );
            continue;
        }

        if *tmpl == "/requirements/{id}/cases" {
            probed.insert((tmpl, "POST"));
            // Body case_ids from another project.
            let path = format!("/requirements/{}/cases", graph_a.requirement_id);
            let (st, body) = json(
                &app,
                req(
                    "POST",
                    &path,
                    Some(&bound),
                    Some(json!({"case_ids": [graph_b.case_id]})),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "foreign case link: {body}");
            // Foreign requirement id → 403
            let path_b = format!("/requirements/{}/cases", graph_b.requirement_id);
            let (st, body) = json(
                &app,
                req(
                    "POST",
                    &path_b,
                    Some(&bound),
                    Some(json!({"case_ids": [graph_a.case_id]})),
                ),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
            let (st_u, _) = json(
                &app,
                req(
                    "POST",
                    &path_b,
                    Some(&unbound),
                    Some(json!({"case_ids": [graph_b.case_id]})),
                ),
            )
            .await;
            assert_ne!(st_u, StatusCode::FORBIDDEN);
            continue;
        }

        for (method, body) in methods_and_body(tmpl, &graph_b, actor_id) {
            probed.insert((tmpl, method));
            let path = fill(tmpl, &graph_b);
            let bound_fut = json(&app, req(method, &path, Some(&bound), body.clone()));
            let (st, resp) = tokio::time::timeout(std::time::Duration::from_secs(2), bound_fut)
                .await
                .unwrap_or_else(|_| {
                    panic!("bound {method} {path} ({tmpl}) hung instead of returning 403")
                });
            assert_eq!(
                st,
                StatusCode::FORBIDDEN,
                "bound {method} {path} ({tmpl}): {resp}"
            );
            // SSE/ping/recommend do not finish a normal JSON body after authz.
            let open_ended = *tmpl == "/webhooks/{id}/ping"
                || *tmpl == "/projects/{project_id}/recommend"
                || *tmpl == "/runs/{id}/events";
            if open_ended {
                if let Ok((st_u, resp_u)) = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    json(&app, req(method, &path, Some(&unbound), body)),
                )
                .await
                {
                    assert_ne!(
                        st_u,
                        StatusCode::FORBIDDEN,
                        "unbound unexpectedly forbidden {method} {path}: {resp_u}"
                    );
                }
                // Timeout means the handler is still streaming/working after authz → not 403.
            } else {
                let (st_u, resp_u) = json(&app, req(method, &path, Some(&unbound), body)).await;
                assert_ne!(
                    st_u,
                    StatusCode::FORBIDDEN,
                    "unbound unexpectedly forbidden {method} {path}: {resp_u}"
                );
            }
        }
    }

    // DELETE methods: disposable B rows so unbound success cannot starve later asserts.
    async fn assert_delete_403(
        app: &axum::Router,
        bound: &str,
        unbound: &str,
        path: &str,
        tmpl: &str,
    ) {
        let (st, resp) = json(app, req("DELETE", path, Some(bound), None)).await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "bound DELETE {path} ({tmpl}): {resp}"
        );
        let (st_u, resp_u) = json(app, req("DELETE", path, Some(unbound), None)).await;
        assert_ne!(
            st_u,
            StatusCode::FORBIDDEN,
            "unbound unexpectedly forbidden DELETE {path}: {resp_u}"
        );
    }

    let folder_del: Uuid = sqlx::query_scalar(
        "INSERT INTO folders (project_id, name, parent_id) VALUES ($1, 'del', NULL) RETURNING id",
    )
    .bind(b)
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/folders/{folder_del}"),
        "/folders/{id}",
    )
    .await;
    probed.insert(("/folders/{id}", "DELETE"));

    let case_del = {
        let (st, row) = json(
            &app,
            req(
                "POST",
                &format!("/projects/{b}/cases"),
                Some(&unbound),
                Some(json!({"title": "del-case", "folder_id": graph_b.folder_id})),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{row}");
        Uuid::parse_str(row["id"].as_str().unwrap()).unwrap()
    };
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/cases/{case_del}"),
        "/cases/{id}",
    )
    .await;
    probed.insert(("/cases/{id}", "DELETE"));

    let shared_del: Uuid = sqlx::query_scalar(
        "INSERT INTO shared_steps (project_id, name, content) VALUES ($1, 'del', '{}'::jsonb) RETURNING id",
    )
    .bind(b)
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/shared-steps/{shared_del}"),
        "/shared-steps/{id}",
    )
    .await;
    probed.insert(("/shared-steps/{id}", "DELETE"));

    let art_del: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key
        ) VALUES ($1, $2, 'log', 'd.txt', 'text/plain', 1, '00', $3)
        RETURNING id
        "#,
    )
    .bind(graph_b.result_id)
    .bind(b)
    .bind(format!("{b}/{}", Uuid::new_v4()))
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/results/{}/artifacts/{art_del}", graph_b.result_id),
        "/results/{id}/artifacts/{artifact_id}",
    )
    .await;
    probed.insert(("/results/{id}/artifacts/{artifact_id}", "DELETE"));

    let req_del: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO requirements (project_id, external_key, title, description)
        VALUES ($1, $2, 'del', '') RETURNING id
        "#,
    )
    .bind(b)
    .bind(format!("DEL-{}", Uuid::new_v4()))
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/requirements/{req_del}"),
        "/requirements/{id}",
    )
    .await;
    probed.insert(("/requirements/{id}", "DELETE"));
    // Link-cases DELETE uses query params; still hits require_owned on the requirement.
    probed.insert(("/requirements/{id}/cases", "DELETE"));
    let (st, resp) = json(
        &app,
        req(
            "DELETE",
            &format!(
                "/requirements/{}/cases?case_id={}",
                graph_b.requirement_id, graph_b.case_id
            ),
            Some(&bound),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{resp}");
    let (st_u, _) = json(
        &app,
        req(
            "DELETE",
            &format!(
                "/requirements/{}/cases?case_id={}",
                graph_b.requirement_id, graph_b.case_id
            ),
            Some(&unbound),
            None,
        ),
    )
    .await;
    assert_ne!(st_u, StatusCode::FORBIDDEN);

    let att_del: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO attachments (
            owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key
        ) VALUES ('case', $1, $2, 'd.bin', 'application/octet-stream', 1, '00', $3)
        RETURNING id
        "#,
    )
    .bind(graph_b.case_id)
    .bind(b)
    .bind(format!("{b}/{}", Uuid::new_v4()))
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/attachments/{att_del}"),
        "/attachments/{id}",
    )
    .await;
    probed.insert(("/attachments/{id}", "DELETE"));

    let hook_del: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhooks (project_id, url, events, secret)
        VALUES ($1, 'https://example.com/del', ARRAY['run.updated'], 's') RETURNING id
        "#,
    )
    .bind(b)
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/webhooks/{hook_del}"),
        "/webhooks/{id}",
    )
    .await;
    probed.insert(("/webhooks/{id}", "DELETE"));

    let c = create_project(&app, &session, "boundC").await;
    assert_delete_403(
        &app,
        &bound,
        &unbound,
        &format!("/projects/{c}"),
        "/projects/{id}",
    )
    .await;
    probed.insert(("/projects/{id}", "DELETE"));

    // Body FK scoping: foreign IDs under project A must 400 (not silently cross-write).
    let fk_cases: Vec<(&str, String, Value)> = vec![
        (
            "POST",
            format!("/projects/{a}/cases"),
            json!({"title": "x", "folder_id": graph_b.folder_id}),
        ),
        (
            "POST",
            format!("/projects/{a}/cases"),
            json!({
                "title": "x",
                "folder_id": graph_a.folder_id,
                "steps": [{"action": "a", "expected": "e", "shared_step_id": graph_b.shared_id}]
            }),
        ),
        (
            "PUT",
            format!("/cases/{}", graph_a.case_id),
            json!({"title": "x", "folder_id": graph_b.folder_id}),
        ),
        (
            "PUT",
            format!("/cases/{}/steps", graph_a.case_id),
            json!([{"action": "a", "expected": "e", "shared_step_id": graph_b.shared_id}]),
        ),
        (
            "POST",
            format!("/cases/{}/versions", graph_a.case_id),
            json!({
                "summary": "s",
                "preconditions": "",
                "steps": [{"action": "a", "expected": "e", "shared_step_id": graph_b.shared_id}]
            }),
        ),
        (
            "POST",
            format!("/projects/{a}/folders"),
            json!({"name": "child", "parent_id": graph_b.folder_id}),
        ),
        (
            "PUT",
            format!("/folders/{}", graph_a.folder_id),
            json!({"parent_id": graph_b.folder_id}),
        ),
        (
            "POST",
            format!("/projects/{a}/plans"),
            json!({"name": "p", "milestone_id": graph_b.milestone_id}),
        ),
        (
            "PUT",
            format!("/plans/{}", graph_a.plan_id),
            json!({"name": "p2", "description": "", "milestone_id": graph_b.milestone_id}),
        ),
        (
            "POST",
            format!("/projects/{a}/milestones"),
            json!({"name": "m", "parent_id": graph_b.milestone_id}),
        ),
        (
            "POST",
            format!("/projects/{a}/requirements"),
            json!({
                "external_key": format!("FK-{}", Uuid::new_v4()),
                "title": "t",
                "parent_id": graph_b.requirement_id
            }),
        ),
        (
            "PUT",
            format!("/requirements/{}", graph_a.requirement_id),
            json!({
                "external_key": format!("FK-{}", Uuid::new_v4()),
                "title": "t2",
                "description": "",
                "parent_id": graph_b.requirement_id
            }),
        ),
        (
            "POST",
            format!("/projects/{a}/runs"),
            json!({
                "name": "rx",
                "include_all": true,
                "plan_id": graph_b.plan_id,
                "milestone_id": null
            }),
        ),
        (
            "POST",
            format!("/projects/{a}/runs"),
            json!({
                "name": "ry",
                "include_all": true,
                "plan_id": null,
                "milestone_id": graph_b.milestone_id
            }),
        ),
        (
            "POST",
            "/imports/testlink-xml".to_string(),
            json!({
                "project_id": a,
                "folder_id": graph_b.folder_id,
                "content": "<?xml version=\"1.0\"?><testsuite></testsuite>"
            }),
        ),
        (
            "POST",
            "/imports/testrail-csv".to_string(),
            json!({
                "project_id": a,
                "folder_id": graph_b.folder_id,
                "content": "Title,Section\n"
            }),
        ),
        (
            "POST",
            "/ai/draft-case".to_string(),
            json!({
                "title": "x",
                "context": "",
                "requirement_id": graph_b.requirement_id
            }),
        ),
    ];
    for (method, path, body) in fk_cases {
        let expect = if path == "/ai/draft-case" {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::BAD_REQUEST
        };
        let (st, resp) = json(&app, req(method, &path, Some(&bound), Some(body))).await;
        assert_eq!(st, expect, "foreign body FK {method} {path}: {resp}");
    }

    // Partial foreign case_ids must not write any requirement_cases rows.
    let before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM requirement_cases WHERE requirement_id = $1")
            .bind(graph_a.requirement_id)
            .fetch_one(&state.db)
            .await
            .unwrap();
    let (st, resp) = json(
        &app,
        req(
            "POST",
            &format!("/requirements/{}/cases", graph_a.requirement_id),
            Some(&bound),
            Some(json!({"case_ids": [graph_a.case_id, graph_b.case_id]})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "partial foreign link: {resp}");
    let after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM requirement_cases WHERE requirement_id = $1")
            .bind(graph_a.requirement_id)
            .fetch_one(&state.db)
            .await
            .unwrap();
    assert_eq!(after, before, "no links written on partial foreign batch");

    // Duplicate own case_ids succeed after dedupe (parity with main).
    let (st, resp) = json(
        &app,
        req(
            "POST",
            &format!("/requirements/{}/cases", graph_a.requirement_id),
            Some(&bound),
            Some(json!({"case_ids": [graph_a.case_id, graph_a.case_id]})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "duplicate own case_ids: {resp}");
    assert_eq!(resp["linked"], 1, "{resp}");

    // Two steps may share one shared_step_id (dedupe must not reject as missing).
    let (st, ver) = json(
        &app,
        req(
            "PUT",
            &format!("/cases/{}/steps", graph_a.case_id),
            Some(&session),
            Some(json!([
                {"action": "a1", "expected": "e1", "shared_step_id": graph_a.shared_id},
                {"action": "a2", "expected": "e2", "shared_step_id": graph_a.shared_id}
            ])),
        ),
    )
    .await;
    assert!(
        st.is_success(),
        "duplicate shared_step_id on two steps: {ver}"
    );
    let (st, steps) = json(
        &app,
        req(
            "GET",
            &format!("/cases/{}/steps", graph_a.case_id),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{steps}");
    assert_eq!(
        steps["items"].as_array().map(|i| i.len()),
        Some(2),
        "expected two saved steps: {steps}"
    );

    // owner_type=step attachments resolve via Owned::CaseStep.
    let (st, ver) = json(
        &app,
        req(
            "PUT",
            &format!("/cases/{}/steps", graph_a.case_id),
            Some(&session),
            Some(json!([{"action": "click", "expected": "ok"}])),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ver}");
    let step_id: Uuid = sqlx::query_scalar(
        r#"
        SELECT cs.id
        FROM case_steps cs
        JOIN case_versions cv ON cv.id = cs.case_version_id
        WHERE cv.case_id = $1
        ORDER BY cs.position
        LIMIT 1
        "#,
    )
    .bind(graph_a.case_id)
    .fetch_one(&state.db)
    .await
    .unwrap();
    let boundary = "----step";
    let multipart = |owner_id: Uuid, project_id: Uuid| {
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"owner_type\"\r\n\r\nstep\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"owner_id\"\r\n\r\n{owner_id}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"project_id\"\r\n\r\n{project_id}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"s.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nx\r\n\
             --{boundary}--\r\n"
        )
    };
    let post = |body: String| {
        Request::builder()
            .method("POST")
            .uri("/attachments")
            .header("authorization", format!("Bearer {bound}"))
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap()
    };
    let (st, resp) = json(&app, post(multipart(step_id, a))).await;
    assert_eq!(st, StatusCode::CREATED, "step owner_type upload: {resp}");

    // Foreign B step under project A must 400.
    let (st, ver_b) = json(
        &app,
        req(
            "PUT",
            &format!("/cases/{}/steps", graph_b.case_id),
            Some(&session),
            Some(json!([{"action": "foreign", "expected": "ok"}])),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ver_b}");
    let step_b: Uuid = sqlx::query_scalar(
        r#"
        SELECT cs.id
        FROM case_steps cs
        JOIN case_versions cv ON cv.id = cs.case_version_id
        WHERE cv.case_id = $1
        ORDER BY cs.position
        LIMIT 1
        "#,
    )
    .bind(graph_b.case_id)
    .fetch_one(&state.db)
    .await
    .unwrap();
    let (st, resp) = json(&app, post(multipart(step_b, a))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "foreign step upload: {resp}");

    // Every router method must be probed or on the template skip list.
    for &(tmpl, method) in router_route_methods() {
        if SKIP.contains(&tmpl) {
            continue;
        }
        assert!(
            probed.contains(&(tmpl, method)),
            "route method not probed and template not on skip list: {method} {tmpl}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_token_mint_list_and_unbound_gates(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "mintA").await;
    let b = create_project(&app, &session, "mintB").await;
    let (_id, bound) = mint(&app, &session, &["admin"], Some(a)).await;

    let (st, body) = json(
        &app,
        req(
            "POST",
            "/auth/tokens",
            Some(&bound),
            Some(json!({"name":"x","scopes":["cases.read"],"project_id":null})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    let (st, body) = json(
        &app,
        req(
            "POST",
            "/auth/tokens",
            Some(&bound),
            Some(json!({"name":"x","scopes":["cases.read"],"project_id": b})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    let (st, body) = json(
        &app,
        req(
            "POST",
            "/auth/tokens",
            Some(&bound),
            Some(json!({"name":"x","scopes":["cases.read"],"project_id": a})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    let missing = Uuid::new_v4();
    let (st, body) = json(
        &app,
        req(
            "POST",
            "/auth/tokens",
            Some(&session),
            Some(json!({"name":"x","scopes":["cases.read"],"project_id": missing})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
}

#[sqlx::test(migrations = "./migrations")]
async fn project_bound_token_forbidden_on_other_project(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "projA").await;
    let b = create_project(&app, &session, "projB").await;
    let (_id, bound) = mint(&app, &session, &["cases.read", "cases.write"], Some(a)).await;
    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{a}"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, body) = json(
        &app,
        req("GET", &format!("/projects/{b}"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
}

#[sqlx::test(migrations = "./migrations")]
async fn token_secret_hashed_and_revocation_blocks_use(pool: PgPool) {
    let (app, state, session) = boot(pool).await;
    let (id, raw) = mint(&app, &session, &["cases.read"], None).await;
    let stored: String = sqlx::query_scalar("SELECT token_hash FROM api_tokens WHERE id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_ne!(stored, raw);
    assert_eq!(stored, hash_token(&raw));
    let (st, _) = json(
        &app,
        req(
            "DELETE",
            &format!("/auth/tokens/{id}"),
            Some(&session),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = json(&app, req("GET", "/projects", Some(&raw), None)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_patch_and_lone_admin_self_demote(pool: PgPool) {
    let (app, state, admin_session) = boot(pool.clone()).await;
    let pw = suitrun::auth::hash_password("tester-pass-12").unwrap();
    let user_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ('tester@suitrun.local', 'Tester', $1, '00000000-0000-4000-8000-000000000003', 'local')
        RETURNING id
        "#,
    )
    .bind(pw)
    .fetch_one(&state.db)
    .await
    .unwrap();

    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(&admin_session),
            Some(json!({"role":"viewer"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let admin_id: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
            .fetch_one(&state.db)
            .await
            .unwrap();
    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{admin_id}"),
            Some(&admin_session),
            Some(json!({"role":"lead"})),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "lone admin self-demote: {body}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn last_admin_blocks_while_rows_locked(pool: PgPool) {
    let (app, state, admin_session) = boot(pool.clone()).await;
    let admin_id: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
            .fetch_one(&state.db)
            .await
            .unwrap();

    let mut hold = state.db.begin().await.unwrap();
    let _: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT u.id FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE r.name = 'admin' AND u.is_active
        ORDER BY u.id
        FOR UPDATE OF u
        "#,
    )
    .fetch_all(&mut *hold)
    .await
    .unwrap();

    let app2 = app.clone();
    let session = admin_session.clone();
    let pending = tokio::spawn(async move {
        json(
            &app2,
            req(
                "PATCH",
                &format!("/admin/users/{admin_id}"),
                Some(&session),
                Some(json!({"role": "viewer"})),
            ),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !pending.is_finished(),
        "PATCH should still be waiting on FOR UPDATE"
    );

    hold.commit().await.unwrap();
    let (st, body) = pending.await.unwrap();
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "lone admin self-demote after unlock: {body}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_token_cannot_replay_foreign_idempotency_key(pool: PgPool) {
    let (app, state, session) = boot(pool).await;
    let a = create_project(&app, &session, "idemA").await;
    let b = create_project(&app, &session, "idemB").await;
    let graph_b = seed_project_graph(&app, &state, &session, b).await;
    let (_id, bound) = mint(&app, &session, &["admin"], Some(a)).await;

    let body = json!({
        "results": [{"case_title": "authz-case", "status": "passed"}]
    });
    let uri = format!("/runs/{}/results/bulk", graph_b.run_id);
    let make = |token: &str, payload: &Value| {
        Request::builder()
            .method("POST")
            .uri(&uri)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("idempotency-key", "cross-project-key")
            .body(Body::from(serde_json::to_vec(payload).unwrap()))
            .unwrap()
    };

    let (st, first) = json(&app, make(&session, &body)).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["created"], 1);

    let (st, replay) = json(&app, make(&bound, &body)).await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "bound token must not replay foreign idempotency cache: {replay}"
    );
}
