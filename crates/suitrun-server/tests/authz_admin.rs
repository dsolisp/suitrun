//! Project-scoped API tokens (#85) and admin/OIDC allowlist (#87).

mod common;

use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use common::{boot, create_project, json, mint, req};
use suitrun::api::router_path_templates;
use suitrun::auth::hash_token;

/// Seed enough entities under `project_id` for ID-keyed authz probes.
async fn seed_project_graph(app: &axum::Router, session: &str, project_id: Uuid) -> ProjectGraph {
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
    let folder_id = folders["items"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|f| f["id"].as_str())
        .map(|s| Uuid::parse_str(s).unwrap())
        .unwrap_or_else(|| {
            panic!("expected a folder for project {pid}: {folders}");
        });

    let (st, case) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/cases"),
            Some(session),
            Some(json!({"title": "c1", "folder_id": folder_id})),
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
            Some(json!({"name": "ss1"})),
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

    let (st, plan) = json(
        app,
        req(
            "POST",
            &format!("/projects/{pid}/plans"),
            Some(session),
            Some(json!({"name": "p1"})),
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
            Some(json!({"name": "g1"})),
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
            Some(json!({"name": "m1", "parent_id": null})),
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
            Some(json!({"external_key": "REQ-1", "title": "req", "parent_id": null})),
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
        plan_id,
        group_id,
        milestone_id,
        requirement_id,
        webhook_id,
    }
}

struct ProjectGraph {
    project_id: Uuid,
    folder_id: Uuid,
    case_id: Uuid,
    shared_id: Uuid,
    run_id: Uuid,
    plan_id: Uuid,
    group_id: Uuid,
    milestone_id: Uuid,
    requirement_id: Uuid,
    webhook_id: Uuid,
}

fn fill_template(tmpl: &str, other: &ProjectGraph, random: Uuid) -> String {
    tmpl.replace("{project_id}", &other.project_id.to_string())
        .replace("{group_id}", &other.group_id.to_string())
        .replace("{artifact_id}", &random.to_string())
        .replace("{id}", &pick_id(tmpl, other, random).to_string())
}

fn pick_id(tmpl: &str, g: &ProjectGraph, random: Uuid) -> Uuid {
    if tmpl.starts_with("/folders/") {
        g.folder_id
    } else if tmpl.starts_with("/cases/") {
        g.case_id
    } else if tmpl.starts_with("/shared-steps/") {
        g.shared_id
    } else if tmpl.starts_with("/runs/") {
        g.run_id
    } else if tmpl.starts_with("/plans/") {
        g.plan_id
    } else if tmpl.starts_with("/milestones/") {
        g.milestone_id
    } else if tmpl.starts_with("/requirements/") {
        g.requirement_id
    } else if tmpl.starts_with("/webhooks/") {
        g.webhook_id
    } else if tmpl.starts_with("/projects/{id}") || tmpl == "/projects/{id}" {
        g.project_id
    } else if tmpl.starts_with("/clusters/")
        || tmpl.starts_with("/results/")
        || tmpl.starts_with("/attachments/")
        || tmpl.starts_with("/tests/")
        || tmpl.starts_with("/admin/users/")
        || tmpl.starts_with("/auth/tokens/")
    {
        random
    } else {
        g.project_id
    }
}

fn project_scoped(tmpl: &str) -> bool {
    tmpl.contains("{project_id}")
        || tmpl.contains("{group_id}")
        || tmpl.starts_with("/folders/")
        || tmpl.starts_with("/cases/")
        || tmpl.starts_with("/shared-steps/")
        || tmpl.starts_with("/runs/")
        || tmpl.starts_with("/plans/")
        || tmpl.starts_with("/milestones/")
        || tmpl.starts_with("/requirements/")
        || tmpl.starts_with("/webhooks/")
        || tmpl.starts_with("/clusters/")
        || tmpl.starts_with("/results/")
        || tmpl.starts_with("/attachments/")
        || tmpl == "/projects/{id}"
        || tmpl.starts_with("/search")
}

fn methods_for(tmpl: &str) -> &'static [&'static str] {
    match tmpl {
        "/projects" => &["GET", "POST"],
        "/search" => &["GET"],
        "/admin/users" => &["GET"],
        t if t.ends_with("/ping") => &["POST"],
        t if t.contains("/override")
            || t.contains("/defects")
            || t.contains("/quarantine")
            || t.contains("/results/bulk")
            || t.contains("/cases") && t.starts_with("/requirements/")
            || t.ends_with("/artifacts")
            || t == "/attachments" =>
        {
            &["POST"]
        }
        t if t.ends_with("/events") => &["GET"],
        _ => &["GET", "PUT", "DELETE", "PATCH", "POST"],
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn project_bound_token_forbidden_on_other_project(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "projA").await;
    let b = create_project(&app, &session, "projB").await;
    let (_id, bound) = mint(&app, &session, &["cases.read", "cases.write"], Some(a)).await;
    let (_id, unbound) = mint(&app, &session, &["cases.read"], None).await;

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
    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{b}/cases"), Some(&bound), None),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = json(
        &app,
        req("GET", &format!("/projects/{b}"), Some(&unbound), None),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_token_table_403_on_foreign_project_routes(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "boundA").await;
    let b = create_project(&app, &session, "boundB").await;
    let other = seed_project_graph(&app, &session, b).await;
    let (_id, bound) = mint(&app, &session, &["admin"], Some(a)).await;
    let random = Uuid::new_v4();

    for tmpl in router_path_templates() {
        if !project_scoped(tmpl) {
            continue;
        }
        // Bound tokens must not create projects / list all users.
        if *tmpl == "/projects" || *tmpl == "/admin/users" {
            for method in ["GET", "POST"] {
                if *tmpl == "/admin/users" && method == "POST" {
                    continue;
                }
                let (st, body) = json(
                    &app,
                    req(
                        method,
                        tmpl,
                        Some(&bound),
                        if method == "GET" {
                            None
                        } else {
                            Some(json!({"key":"x","name":"x"}))
                        },
                    ),
                )
                .await;
                if *tmpl == "/projects" && method == "GET" {
                    // Filtered list: only bound project, never 403.
                    assert_eq!(st, StatusCode::OK, "{tmpl} {method} {body}");
                    let items = body["items"].as_array().unwrap();
                    assert!(items.iter().all(|i| i["id"] == a.to_string()));
                    continue;
                }
                assert_eq!(
                    st,
                    StatusCode::FORBIDDEN,
                    "expected 403 for {method} {tmpl}: {body}"
                );
            }
            continue;
        }
        if *tmpl == "/search" {
            let (st, body) = json(
                &app,
                req(
                    "GET",
                    &format!("/search?q=c&project_id={b}"),
                    Some(&bound),
                    None,
                ),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "search other project: {body}");
            let (st, body) = json(&app, req("GET", "/search?q=c", Some(&bound), None)).await;
            assert_eq!(st, StatusCode::OK, "{body}");
            let items = body["items"].as_array().unwrap();
            assert!(items.iter().all(|i| i["project_id"] == a.to_string()));
            continue;
        }

        let path = fill_template(tmpl, &other, random);
        for method in methods_for(tmpl) {
            let body = match *method {
                "GET" | "DELETE" => None,
                _ => Some(json!({})),
            };
            let (st, resp) = json(&app, req(method, &path, Some(&bound), body)).await;
            // Ownership miss → 404; cross-project → 403. Never 2xx.
            // 422: JSON extractor rejects empty bodies before the handler's
            // require_project runs; still not a successful cross-project access.
            assert!(
                matches!(
                    st,
                    StatusCode::FORBIDDEN
                        | StatusCode::NOT_FOUND
                        | StatusCode::BAD_REQUEST
                        | StatusCode::UNPROCESSABLE_ENTITY
                        | StatusCode::METHOD_NOT_ALLOWED
                ),
                "unexpected {st} for {method} {path} ({tmpl}): {resp}"
            );
            assert!(
                !st.is_success(),
                "bound token succeeded on foreign route {method} {path}: {resp}"
            );
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_token_mint_list_search_and_unbound_gates(pool: PgPool) {
    let (app, _state, session) = boot(pool).await;
    let a = create_project(&app, &session, "mintA").await;
    let b = create_project(&app, &session, "mintB").await;
    let (_id, bound) = mint(&app, &session, &["admin", "cases.read"], Some(a)).await;

    // Bound + admin cannot mint unbound or other-project tokens.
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

    // create_project / list_users require unbound.
    let (st, _) = json(
        &app,
        req(
            "POST",
            "/projects",
            Some(&bound),
            Some(json!({"key":"nope","name":"nope"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = json(&app, req("GET", "/admin/users", Some(&bound), None)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, listed) = json(&app, req("GET", "/projects", Some(&bound), None)).await;
    assert_eq!(st, StatusCode::OK, "{listed}");
    let ids: Vec<&str> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![a.to_string().as_str()]);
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

    let (st, _) = json(&app, req("GET", "/projects", Some(&raw), None)).await;
    assert_eq!(st, StatusCode::OK);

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
async fn admin_patch_role_and_deactivate_blocks_login_and_tokens(pool: PgPool) {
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
    assert_eq!(body["role"], "viewer");

    let (st, body) = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{user_id}"),
            Some(&admin_session),
            Some(json!({"is_active": false})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    let (st, _) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"tester@suitrun.local","password":"tester-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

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
            Some(json!({"is_active": false})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");

    // Lone admin cannot demote themselves.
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
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
}

#[sqlx::test(migrations = "./migrations")]
async fn last_admin_concurrent_demotion_keeps_one(pool: PgPool) {
    let (app, state, admin_session) = boot(pool.clone()).await;
    let admin_a: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@suitrun.local'")
            .fetch_one(&state.db)
            .await
            .unwrap();

    let pw = suitrun::auth::hash_password("admin2-pass-12").unwrap();
    let admin_b: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, display_name, password_hash, global_role_id, auth_provider)
        VALUES ('admin2@suitrun.local', 'Admin2', $1, '00000000-0000-4000-8000-000000000001', 'local')
        RETURNING id
        "#,
    )
    .bind(pw)
    .fetch_one(&state.db)
    .await
    .unwrap();

    let (st, login_b) = json(
        &app,
        req(
            "POST",
            "/auth/login",
            None,
            Some(json!({"email":"admin2@suitrun.local","password":"admin2-pass-12"})),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{login_b}");
    let session_b = login_b["token"].as_str().unwrap().to_string();

    // Self-demotion keeps both actors authorized through FromRequestParts while
    // FOR UPDATE serializes the last-admin check (cross-demotion can 403 after
    // the peer loses users.manage).
    let fut_a = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{admin_a}"),
            Some(&admin_session),
            Some(json!({"role":"viewer"})),
        ),
    );
    let fut_b = json(
        &app,
        req(
            "PATCH",
            &format!("/admin/users/{admin_b}"),
            Some(&session_b),
            Some(json!({"role":"viewer"})),
        ),
    );
    let ((st_a, body_a), (st_b, body_b)) = tokio::join!(fut_a, fut_b);
    let ok = [st_a, st_b]
        .iter()
        .filter(|s| **s == StatusCode::OK)
        .count();
    let bad = [st_a, st_b]
        .iter()
        .filter(|s| **s == StatusCode::BAD_REQUEST)
        .count();
    assert_eq!(ok + bad, 2, "a={st_a}/{body_a} b={st_b}/{body_b}");
    assert_eq!(ok, 1, "exactly one demotion should succeed");
    assert_eq!(bad, 1, "the other must hit last-admin lockout");

    let active_admins: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM users u
        JOIN roles r ON r.id = u.global_role_id
        WHERE r.name = 'admin' AND u.is_active
        "#,
    )
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_eq!(active_admins, 1);
}
