use super::prelude::*;
use crate::auth::{CasesView, IntegrationsManage, ReportsView};
use crate::webhooks::{ping_webhook, validate_webhook_url};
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
    pub items: Vec<SearchHit>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

fn like_pattern(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    format!("%{escaped}%")
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/reports/summary", tag = "reports", security(("bearer" = [])), params(("project_id" = Uuid, Path)),
    responses((status = 200, description = "Summary", body = ProjectReportSummary)))]
pub(crate) async fn report_summary(
    State(state): State<AppState>,
    user: ReportsView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<ProjectReportSummary>> {
    user.require_project(project_id)?;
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
    user: ReportsView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<RunReportSummary>> {
    user.require_owned(&state.db, Owned::Run, id).await?;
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
pub struct RunCompareQuery {
    /// Baseline run to diff against (same project).
    pub base: Uuid,
    #[serde(default = "super::default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct RunCompareItem {
    /// `newly_failing` | `fixed` | `still_failing` | `only_in_head` | `only_in_base`
    pub bucket: String,
    pub case_id: Uuid,
    pub external_key: String,
    pub title: String,
    pub head_status: Option<String>,
    pub base_status: Option<String>,
    /// True when the case is quarantined or on a flaky-candidate cluster (not a clean regression).
    pub flaky_or_quarantined: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RunCompare {
    pub head_run_id: Uuid,
    pub base_run_id: Uuid,
    pub items: Vec<RunCompareItem>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/compare",
    tag = "reports",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Head run id"), RunCompareQuery),
    responses(
        (status = 200, description = "Diff of head vs base by case", body = RunCompare),
        (status = 403, description = "Cross-project or bound-token denial", body = crate::error::ErrorBody),
        (status = 404, description = "Run not found", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn compare_runs(
    State(state): State<AppState>,
    user: ReportsView,
    Path(head_id): Path<Uuid>,
    Query(q): Query<RunCompareQuery>,
) -> AppResult<Json<RunCompare>> {
    let head_project = user.require_owned(&state.db, Owned::Run, head_id).await?;
    let base_project = user.require_owned(&state.db, Owned::Run, q.base).await?;
    if head_project != base_project {
        return Err(AppError::Forbidden);
    }
    let (limit, offset) = ListQuery {
        limit: q.limit,
        offset: q.offset,
    }
    .bounds();

    // One query: full outer join tests by case_id, classify buckets, page.
    let items: Vec<RunCompareItem> = sqlx::query_as(
        r#"
        WITH paired AS (
            SELECT
                COALESCE(h.case_id, b.case_id) AS case_id,
                h.latest_status AS head_status,
                b.latest_status AS base_status
            FROM (SELECT case_id, latest_status FROM tests WHERE run_id = $1) h
            FULL OUTER JOIN (SELECT case_id, latest_status FROM tests WHERE run_id = $2) b
                ON h.case_id = b.case_id
        ),
        classified AS (
            SELECT
                CASE
                    WHEN p.head_status IS NULL THEN 'only_in_base'
                    WHEN p.base_status IS NULL THEN 'only_in_head'
                    WHEN p.head_status IN ('failed', 'quarantined')
                         AND p.base_status NOT IN ('failed', 'quarantined')
                        THEN 'newly_failing'
                    WHEN p.base_status IN ('failed', 'quarantined')
                         AND p.head_status NOT IN ('failed', 'quarantined')
                        THEN 'fixed'
                    WHEN p.head_status IN ('failed', 'quarantined')
                         AND p.base_status IN ('failed', 'quarantined')
                        THEN 'still_failing'
                    ELSE NULL
                END AS bucket,
                p.case_id,
                c.external_key,
                c.title,
                p.head_status,
                p.base_status,
                (
                    COALESCE(p.head_status, '') = 'quarantined'
                    OR COALESCE(p.base_status, '') = 'quarantined'
                    OR EXISTS (
                        SELECT 1 FROM result_quarantines q
                        WHERE q.case_id = p.case_id
                          AND q.released_at IS NULL
                          AND q.expires_at > now()
                    )
                    OR EXISTS (
                        SELECT 1
                        FROM result_cluster_members m
                        JOIN results r ON r.id = m.result_id
                        JOIN tests t ON t.id = r.test_id
                        JOIN result_clusters rc ON rc.id = m.cluster_id
                        WHERE t.case_id = p.case_id
                          AND rc.run_id = $1
                          AND COALESCE((rc.flake_stats->>'is_flaky_candidate')::boolean, false)
                    )
                ) AS flaky_or_quarantined
            FROM paired p
            JOIN cases c ON c.id = p.case_id
        )
        SELECT bucket, case_id, external_key, title, head_status, base_status, flaky_or_quarantined
        FROM classified
        WHERE bucket IS NOT NULL
        ORDER BY
            CASE bucket
                WHEN 'newly_failing' THEN 0
                WHEN 'still_failing' THEN 1
                WHEN 'fixed' THEN 2
                WHEN 'only_in_head' THEN 3
                ELSE 4
            END,
            external_key
        LIMIT $3 OFFSET $4
        "#,
    )
    .bind(head_id)
    .bind(q.base)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    let total: i64 = sqlx::query_scalar(
        r#"
        WITH paired AS (
            SELECT
                h.latest_status AS head_status,
                b.latest_status AS base_status
            FROM (SELECT case_id, latest_status FROM tests WHERE run_id = $1) h
            FULL OUTER JOIN (SELECT case_id, latest_status FROM tests WHERE run_id = $2) b
                ON h.case_id = b.case_id
        )
        SELECT count(*) FROM paired p
        WHERE
            p.head_status IS NULL
            OR p.base_status IS NULL
            OR (p.head_status IN ('failed', 'quarantined')
                AND p.base_status NOT IN ('failed', 'quarantined'))
            OR (p.base_status IN ('failed', 'quarantined')
                AND p.head_status NOT IN ('failed', 'quarantined'))
            OR (p.head_status IN ('failed', 'quarantined')
                AND p.base_status IN ('failed', 'quarantined'))
        "#,
    )
    .bind(head_id)
    .bind(q.base)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(RunCompare {
        head_run_id: head_id,
        base_run_id: q.base,
        items,
        total,
        limit,
        offset,
    }))
}

#[derive(Debug, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    pub q: String,
    pub project_id: Option<Uuid>,
    #[serde(default = "super::default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

#[utoipa::path(get, path = "/api/v1/search", tag = "search", security(("bearer" = [])), params(SearchQuery),
    responses((status = 200, description = "Results", body = SearchOut)))]
pub(crate) async fn search(
    State(state): State<AppState>,
    user: CasesView,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<SearchOut>> {
    let scoped_project = match (user.token_project_id, q.project_id) {
        (Some(bound), Some(pid)) if pid != bound => return Err(AppError::Forbidden),
        (Some(bound), _) => Some(bound),
        (None, pid) => pid,
    };
    let (limit, offset) = ListQuery {
        limit: q.limit,
        offset: q.offset,
    }
    .bounds();
    let pattern = like_pattern(&q.q);
    let (items, total) = if let Some(pid) = scoped_project {
        let items = sqlx::query_as(
            r#"
            SELECT 'case' AS type, id, project_id, external_key, title
            FROM cases
            WHERE project_id = $1
              AND (title ILIKE $2 ESCAPE '\' OR external_key ILIKE $2 ESCAPE '\')
            ORDER BY title
            LIMIT $3 OFFSET $4
            "#,
        )
        .bind(pid)
        .bind(&pattern)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?;
        let total: i64 = sqlx::query_scalar(
            r#"
            SELECT count(*) FROM cases
            WHERE project_id = $1
              AND (title ILIKE $2 ESCAPE '\' OR external_key ILIKE $2 ESCAPE '\')
            "#,
        )
        .bind(pid)
        .bind(&pattern)
        .fetch_one(&state.db)
        .await?;
        (items, total)
    } else {
        let items = sqlx::query_as(
            r#"
            SELECT 'case' AS type, id, project_id, external_key, title
            FROM cases
            WHERE title ILIKE $1 ESCAPE '\' OR external_key ILIKE $1 ESCAPE '\'
            ORDER BY title
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(&pattern)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?;
        let total: i64 = sqlx::query_scalar(
            r#"
            SELECT count(*) FROM cases
            WHERE title ILIKE $1 ESCAPE '\' OR external_key ILIKE $1 ESCAPE '\'
            "#,
        )
        .bind(&pattern)
        .fetch_one(&state.db)
        .await?;
        (items, total)
    };
    Ok(Json(SearchOut {
        query: q.q,
        items,
        total,
        limit,
        offset,
    }))
}

#[utoipa::path(post, path = "/api/v1/webhooks/{id}/ping", tag = "webhooks", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Ping dispatched")))]
pub(crate) async fn ping_webhook_handler(
    State(state): State<AppState>,
    user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require_owned(&state.db, Owned::Webhook, id).await?;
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

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/webhooks", tag = "webhooks", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Webhooks", body = Page<Webhook>)))]
pub(crate) async fn list_webhooks(
    State(state): State<AppState>,
    user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Webhook>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, url, events, is_active, created_at FROM webhooks WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM webhooks WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/webhooks", tag = "webhooks", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateWebhook,
    responses((status = 201, description = "Created", body = WebhookCreated)))]
pub(crate) async fn create_webhook(
    State(state): State<AppState>,
    user: IntegrationsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<(StatusCode, Json<WebhookCreated>)> {
    user.require_project(project_id)?;
    validate_webhook_url(&body.url)?;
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
    user: IntegrationsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateWebhook>,
) -> AppResult<Json<IdUpdated>> {
    user.require_owned(&state.db, Owned::Webhook, id).await?;
    validate_webhook_url(&body.url)?;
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
    user: IntegrationsManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::Webhook, id).await?;
    delete_id(&state.db, "DELETE FROM webhooks WHERE id = $1", id).await
}
