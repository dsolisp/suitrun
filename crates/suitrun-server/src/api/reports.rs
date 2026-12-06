use super::prelude::*;
use crate::auth::{CasesView, IntegrationsManage, ReportsView};
use crate::webhooks::ping_webhook;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct StatusCount {
    pub latest_status: String,
    pub count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct SearchHit {
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub r#type: String,
    pub id: Uuid,
    pub project_id: Uuid,
    pub external_key: String,
    pub title: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Webhook {
    pub id: Uuid,
    pub url: String,
    pub events: Vec<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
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

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProjectReportSummary {
    pub project_id: Uuid,
    pub case_count: i64,
    pub run_count: i64,
    pub tests_by_status: Value,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RunReportSummary {
    pub run_id: Uuid,
    pub total: i64,
    pub by_status: Value,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SearchOut {
    pub query: String,
    pub results: Vec<SearchHit>,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/reports/summary", tag = "reports", security(("bearer" = [])), params(("project_id" = Uuid, Path)),
    responses((status = 200, description = "Summary", body = ProjectReportSummary)))]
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
    let status_rows = list_scoped::<StatusCount>(
        &state.db,
        r#"SELECT t.latest_status, COUNT(*) AS count FROM tests t JOIN runs r ON r.id = t.run_id WHERE r.project_id = $1 GROUP BY t.latest_status"#,
        project_id,
    )
    .await?;
    Ok(Json(ProjectReportSummary {
        project_id,
        case_count,
        run_count,
        tests_by_status: by_status_map(status_rows),
    }))
}

#[utoipa::path(get, path = "/api/v1/runs/{id}/reports/summary", tag = "reports", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Run summary", body = RunReportSummary)))]
pub(crate) async fn run_report_summary(
    State(state): State<AppState>,
    _user: ReportsView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<RunReportSummary>> {
    let status_rows = list_scoped::<StatusCount>(
        &state.db,
        r#"SELECT latest_status, COUNT(*) AS count FROM tests WHERE run_id = $1 GROUP BY latest_status"#,
        id,
    )
    .await?;
    let total: i64 = status_rows.iter().map(|r| r.count).sum();
    Ok(Json(RunReportSummary {
        run_id: id,
        total,
        by_status: by_status_map(status_rows),
    }))
}

#[derive(Debug, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    pub q: String,
    pub project_id: Option<Uuid>,
}

#[utoipa::path(get, path = "/api/v1/search", tag = "search", security(("bearer" = [])), params( ("q" = String, Query, description = "Search query"), ("project_id" = Option<Uuid>, Query, description = "Optional project filter") ),
    responses((status = 200, description = "Results", body = SearchOut)))]
pub(crate) async fn search(
    State(state): State<AppState>,
    _user: CasesView,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<SearchOut>> {
    let pattern = format!("%{}%", q.q);
    let results: Vec<SearchHit> = if let Some(pid) = q.project_id {
        sqlx::query_as(
            r#"SELECT 'case' AS type, id, project_id, external_key, title FROM cases WHERE project_id = $1 AND (title ILIKE $2 OR external_key ILIKE $2) ORDER BY title LIMIT 50"#,
        )
        .bind(pid)
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_as(
            r#"SELECT 'case' AS type, id, project_id, external_key, title FROM cases WHERE title ILIKE $1 OR external_key ILIKE $1 ORDER BY title LIMIT 50"#,
        )
        .bind(&pattern)
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(SearchOut {
        query: q.q,
        results,
    }))
}

#[utoipa::path(post, path = "/api/v1/webhooks/{id}/ping", tag = "webhooks", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Ping dispatched")))]
pub(crate) async fn ping_webhook_handler(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(ping_webhook(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateWebhook {
    pub url: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default = "default_true")]
    pub is_active: bool,
}

fn default_true() -> bool {
    true
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/webhooks", tag = "webhooks", security(("bearer" = [])), params(("project_id" = Uuid, Path)),
    responses((status = 200, description = "Webhooks", body = Vec<Webhook>)))]
pub(crate) async fn list_webhooks(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Vec<Webhook>>> {
    Ok(Json(
        list_scoped(
            &state.db,
            r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC"#,
            project_id,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/webhooks", tag = "webhooks", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateWebhook,
    responses((status = 201, description = "Created", body = WebhookCreated)))]
pub(crate) async fn create_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<WebhookCreated>)> {
    let row = sqlx::query_as(
        r#"INSERT INTO webhooks (project_id, url, secret, events, is_active) VALUES ($1, $2, $3, $4, $5) RETURNING id, url, events"#,
    )
    .bind(project_id)
    .bind(&body.url)
    .bind(&body.secret)
    .bind(&body.events)
    .bind(body.is_active)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[utoipa::path(put, path = "/api/v1/webhooks/{id}", tag = "webhooks", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreateWebhook,
    responses((status = 200, description = "Updated", body = IdUpdated)))]
pub(crate) async fn update_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<IdUpdated>> {
    ensure_affected(
        sqlx::query(
            r#"UPDATE webhooks SET url = $2, secret = $3, events = $4, is_active = $5 WHERE id = $1"#,
        )
        .bind(id)
        .bind(&body.url)
        .bind(&body.secret)
        .bind(&body.events)
        .bind(body.is_active)
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(IdUpdated { id, updated: true }))
}

#[utoipa::path(delete, path = "/api/v1/webhooks/{id}", tag = "webhooks", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_webhook(
    State(state): State<AppState>,
    _user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    delete_id(&state.db, "DELETE FROM webhooks WHERE id = $1", id).await
}
