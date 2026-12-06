use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::test_support::{auth, boot, mock_openai, send};

db_test!(draft_case_model_requirement_and_no_persist, |pool, dir| {
    let draft = json!({
        "title": "Checkout with saved card",
        "summary": "Pay using a vaulted card",
        "preconditions": "User has a saved card",
        "steps": [
            {"action": "Open checkout", "expected": "Checkout form is shown"},
            {"action": "Select saved card", "expected": "Card is selected"},
            {"action": "Confirm payment", "expected": "Order is placed"}
        ]
    });
    let (base_url, requests) = mock_openai(draft).await;
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: "draft-fixture".into(),
        ..AiConfig::default()
    };
    let (_state, app, token) = boot(pool.clone(), &dir, ai).await;

    let key = format!("d{}", &Uuid::new_v4().simple().to_string()[..8]);
    let (_, project) = send(
        &app,
        auth(
            "POST",
            "/projects",
            &token,
            Some(&format!(r#"{{"key":"{key}","name":"Draft"}}"#)),
        ),
    )
    .await;
    let pid = project["id"].as_str().unwrap();
    let (st, req) = send(
        &app,
        auth(
            "POST",
            &format!("/projects/{pid}/requirements"),
            &token,
            Some(
                r#"{"external_key":"REQ-1","title":"Saved card checkout","description":"Must accept vaulted cards","parent_id":null}"#,
            ),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{req}");
    let rid = req["id"].as_str().unwrap();
    let cases_before: i64 = sqlx::query_scalar("SELECT count(*) FROM cases")
        .fetch_one(&pool)
        .await
        .unwrap();

    let (st, body) = send(
        &app,
        auth(
            "POST",
            "/ai/draft-case",
            &token,
            Some(&format!(
                r#"{{"title":"Pay with saved card","context":"happy path","requirement_id":"{rid}","similar_cases":[{{"title":"Guest checkout","summary":"Pay as guest"}}]}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["source"], "model");
    assert_eq!(body["model"], "draft-fixture");
    assert_eq!(body["title"], "Checkout with saved card");
    assert_eq!(body["steps"].as_array().unwrap().len(), 3);
    assert_eq!(body["steps"][0]["action"], "Open checkout");
    assert_eq!(requests.lock().unwrap().len(), 1);

    let prompt = requests.lock().unwrap()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        prompt.contains("Must accept vaulted cards"),
        "requirement text missing from prompt: {prompt}"
    );
    assert!(prompt.contains("Guest checkout"), "{prompt}");

    let cases_after: i64 = sqlx::query_scalar("SELECT count(*) FROM cases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(cases_before, cases_after);

    let missing = Uuid::new_v4();
    let (st, body) = send(
        &app,
        auth(
            "POST",
            "/ai/draft-case",
            &token,
            Some(&format!(
                r#"{{"title":"Pay","context":"","requirement_id":"{missing}"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");

    let empty = json!({
        "title": "x",
        "summary": "y",
        "preconditions": "z",
        "steps": []
    });
    let (base_url, _) = mock_openai(empty).await;
    let (_state, app, token) = boot(
        pool.clone(),
        &dir,
        AiConfig {
            enabled: true,
            base_url,
            model: "empty-steps".into(),
            ..AiConfig::default()
        },
    )
    .await;
    let (st, body) = send(
        &app,
        auth(
            "POST",
            "/ai/draft-case",
            &token,
            Some(r#"{"title":"Empty","context":""}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "unavailable");
    assert!(body["detail"]
        .as_str()
        .unwrap()
        .contains("missing concrete steps"));
});

db_test!(draft_case_unconfigured_is_unavailable, |pool, dir| {
    let (_state, app, token) = boot(pool, &dir, AiConfig::default()).await;
    let (st, body) = send(
        &app,
        auth(
            "POST",
            "/ai/draft-case",
            &token,
            Some(r#"{"title":"Login","context":""}"#),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "unavailable");
    assert!(body["detail"].as_str().unwrap().contains("not configured"));

    // AI off must 503 before any requirement lookup (not 404).
    let missing = Uuid::new_v4();
    let (st, body) = send(
        &app,
        auth(
            "POST",
            "/ai/draft-case",
            &token,
            Some(&format!(
                r#"{{"title":"Login","context":"","requirement_id":"{missing}"}}"#
            )),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "unavailable");
});
