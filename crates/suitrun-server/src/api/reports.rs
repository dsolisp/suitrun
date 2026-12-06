use super::prelude::*;
use crate::auth::{CasesView, IntegrationsManage, ReportsView};
use chrono::{DateTime, Utc};

use crate::webhooks::ping_webhook;

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct StatusCount {
    pub latest_status: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ProjectReportSummary {
    pub project_id: Uuid,
    pub case_count: i64,
    pub run_count: i64,
    pub tests_by_status: Value,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RunReportSummary {
    pub run_id: Uuid,
    pub total: i64,
    pub by_status: Value,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SearchHit {
    #[serde(rename = "type")]
    pub r#type: String,
    pub id: Uuid,
    pub project_id: Uuid,
    pub external_key: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SearchOut {
    pub query: String,
    pub results: Vec<SearchHit>,
}

#[derive(Debug, sqlx::FromRow)]
struct SearchCaseRow {
    id: Uuid,
    project_id: Uuid,
    external_key: String,
    title: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Webhook {
    pub id: Uuid,
    pub url: String,
    pub events: Vec<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct WebhookCreated {
    pub id: Uuid,
    pub url: String,
    pub events: Vec<String>,
}

fn by_status_map(rows: Vec<StatusCount>) -> Value {
    rows.into_iter()
        .map(|r| (r.latest_status, json!(r.count)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub(crate) async fn report_summary(
    State(state): State<AppState>,
    _user: ReportsView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<ProjectReportSummary>> {
    let case_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cases WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let run_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let status_rows = sqlx::query_as::<_, StatusCount>(
        r#"
        SELECT t.latest_status, COUNT(*) AS count
        FROM tests t
        JOIN runs r ON r.id = t.run_id
        WHERE r.project_id = $1
        GROUP BY t.latest_status
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(ProjectReportSummary {
        project_id,
        case_count,
        run_count,
        tests_by_status: by_status_map(status_rows),
    }))
}

pub(crate) async fn run_report_summary(
    State(state): State<AppState>,
    _user: ReportsView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<RunReportSummary>> {
    let status_rows = sqlx::query_as::<_, StatusCount>(
        r#"SELECT latest_status, COUNT(*) AS count FROM tests WHERE run_id = $1 GROUP BY latest_status"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = status_rows.iter().map(|r| r.count).sum();
    Ok(Json(RunReportSummary {
        run_id: id,
        total,
        by_status: by_status_map(status_rows),
    }))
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
) -> AppResult<Json<SearchOut>> {
    let pattern = format!("%{}%", q.q);
    let rows: Vec<SearchCaseRow> = if let Some(pid) = q.project_id {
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
    let results = rows
        .into_iter()
        .map(|r| SearchHit {
            r#type: "case".into(),
            id: r.id,
            project_id: r.project_id,
            external_key: r.external_key,
            title: r.title,
        })
        .collect();
    Ok(Json(SearchOut {
        query: q.q,
        results,
    }))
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
) -> AppResult<Json<Vec<Webhook>>> {
    let rows = sqlx::query_as::<_, Webhook>(
        r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

pub(crate) async fn create_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<WebhookCreated>)> {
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
        Json(WebhookCreated {
            id,
            url: body.url,
            events: body.events,
        }),
    ))
}

pub(crate) async fn update_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<IdUpdated>> {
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
    Ok(Json(IdUpdated { id, updated: true }))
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
