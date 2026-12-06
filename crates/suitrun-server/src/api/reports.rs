use super::prelude::*;
use crate::auth::{CasesView, IntegrationsManage, ReportsView};
use chrono::Utc;
use serde::Deserialize;

use crate::webhooks::ping_webhook;

pub(crate) async fn report_summary(
    State(state): State<AppState>,
    _user: ReportsView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let case_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cases WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let run_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let status_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT t.latest_status, COUNT(*)
        FROM tests t
        JOIN runs r ON r.id = t.run_id
        WHERE r.project_id = $1
        GROUP BY t.latest_status
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    let by_status: Value = status_rows
        .into_iter()
        .map(|(s, c)| (s, json!(c)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    Ok(Json(json!({
        "project_id": project_id,
        "case_count": case_count,
        "run_count": run_count,
        "tests_by_status": by_status
    })))
}

pub(crate) async fn run_report_summary(
    State(state): State<AppState>,
    _user: ReportsView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let status_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT latest_status, COUNT(*) FROM tests WHERE run_id = $1 GROUP BY latest_status"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = status_rows.iter().map(|(_, c)| c).sum();
    let by_status: Value = status_rows
        .into_iter()
        .map(|(s, c)| (s, json!(c)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    Ok(Json(
        json!({ "run_id": id, "total": total, "by_status": by_status }),
    ))
}

#[derive(Debug, Deserialize)]
pub(crate) struct SearchQuery {
    q: String,
    project_id: Option<Uuid>,
}

pub(crate) async fn search(
    State(state): State<AppState>,
    _user: CasesView,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<Value>> {
    let pattern = format!("%{}%", q.q);
    let rows: Vec<(Uuid, Uuid, String, String)> = if let Some(pid) = q.project_id {
        sqlx::query_as(
            r#"
            SELECT id, project_id, external_key, title FROM cases
            WHERE project_id = $1 AND (title ILIKE $2 OR external_key ILIKE $2)
            ORDER BY title LIMIT 50
            "#,
        )
        .bind(pid)
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_as(
            r#"
            SELECT id, project_id, external_key, title FROM cases
            WHERE title ILIKE $1 OR external_key ILIKE $1
            ORDER BY title LIMIT 50
            "#,
        )
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(json!({
        "query": q.q,
        "results": rows.into_iter().map(|(id, project_id, external_key, title)| {
            json!({ "type": "case", "id": id, "project_id": project_id, "external_key": external_key, "title": title })
        }).collect::<Vec<_>>()
    })))
}

pub(crate) async fn ping_webhook_handler(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(ping_webhook(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateWebhook {
    url: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default = "default_true")]
    is_active: bool,
}

fn default_true() -> bool {
    true
}

pub(crate) async fn list_webhooks(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String, Vec<String>, bool, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, url, events, is_active, created_at)| {
            json!({ "id": id, "url": url, "events": events, "is_active": is_active, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhooks (project_id, url, secret, events, is_active)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "url": body.url, "events": body.events })),
    ))
}

pub(crate) async fn update_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"UPDATE webhooks SET url = $2, secret = $3, events = $4, is_active = $5 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(json!({ "id": id, "updated": true })))
}

pub(crate) async fn delete_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let n = sqlx::query("DELETE FROM webhooks WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
