use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, RunsManage};
use axum::body::Body;
use axum::http::header;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Response;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;

use crate::gold;
use crate::jobs;
use crate::labeling::{self, Label, LabelSource, LabelStatus, SuggestedAction};
use crate::state::RunEvent;
use crate::triage::FlakeStats;
use crate::webhooks::enqueue_event_best_effort;
use suitrun_api_types::RawFailure;

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateRun {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub build_label: String,
    pub plan_id: Option<Uuid>,
    pub milestone_id: Option<Uuid>,
    #[serde(default)]
    pub case_ids: Vec<Uuid>,
    #[serde(default)]
    pub folder_id: Option<Uuid>,
    #[serde(default)]
    pub include_all: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Run {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub build_label: String,
    pub status: String,
    pub plan_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_count: Option<i64>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RunCreated {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
    pub test_count: usize,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct TestInRun {
    pub id: Uuid,
    pub case_id: Uuid,
    pub external_key: String,
    pub latest_status: String,
    pub assignee_id: Option<Uuid>,
    pub position: i32,
    pub run_id: Uuid,
}

pub(crate) async fn runs_list(
    state: &AppState,
    project_id: Uuid,
    q: ListQuery,
) -> AppResult<Page<Run>> {
    list_scoped_page(
        &state.db,
        r#"
            SELECT id, project_id, name, NULL::text AS description, build_label, status, plan_id, created_at,
                   NULL::bigint AS test_count
            FROM runs WHERE project_id = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        "SELECT count(*) FROM runs WHERE project_id = $1",
        project_id,
        q,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/runs", tag = "runs", security(("bearer" = [])), params( ("project_id" = Uuid, Path, description = "Project id"), ("limit" = Option<i64>, Query, description = "Page size"), ("offset" = Option<i64>, Query, description = "Offset") ),
    responses((status = 200, description = "Paginated runs", body = Page<Run>)))]
pub(crate) async fn list_runs(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Run>>> {
    user.require_project(project_id)?;
    Ok(Json(runs_list(&state, project_id, q).await?))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/runs", tag = "runs", security(("bearer" = [])), params(("project_id" = Uuid, Path, description = "Project id")), request_body = CreateRun,
    responses((status = 201, description = "Created", body = RunCreated)))]
pub(crate) async fn create_run(
    State(state): State<AppState>,
    user: RunsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRun>,
) -> AppResult<(StatusCode, Json<RunCreated>)> {
    user.require_project(project_id)?;
    if let Some(plan_id) = body.plan_id {
        ensure_in_project(&state.db, Owned::Plan, plan_id, project_id).await?;
    }
    if let Some(milestone_id) = body.milestone_id {
        ensure_in_project(&state.db, Owned::Milestone, milestone_id, project_id).await?;
    }
    let mut tx = state.db.begin().await?;

    let run_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO runs (project_id, plan_id, milestone_id, name, description, build_label, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.plan_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(&body.build_label)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let test_count = if !body.case_ids.is_empty() {
        sqlx::query(
            r#"
            INSERT INTO tests (run_id, case_id, case_version_id, position)
            SELECT $1, c.id, v.id, (row_number() OVER (ORDER BY ord.ord) - 1)::int
            FROM unnest($2::uuid[]) WITH ORDINALITY AS ord(case_id, ord)
            JOIN cases c ON c.id = ord.case_id AND c.project_id = $3
            JOIN case_versions v ON v.case_id = c.id AND v.version = c.current_version
            "#,
        )
        .bind(run_id)
        .bind(&body.case_ids)
        .bind(project_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else if body.folder_id.is_some() || body.include_all {
        sqlx::query(
            r#"
            INSERT INTO tests (run_id, case_id, case_version_id, position)
            SELECT $1, c.id, v.id, (row_number() OVER (ORDER BY c.external_key) - 1)::int
            FROM cases c
            JOIN case_versions v ON v.case_id = c.id AND v.version = c.current_version
            WHERE c.project_id = $2
              AND (
                ($3::uuid IS NOT NULL AND c.folder_id = $3)
                OR ($3::uuid IS NULL AND $4)
              )
            "#,
        )
        .bind(run_id)
        .bind(project_id)
        .bind(body.folder_id)
        .bind(body.include_all)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        0
    };

    tx.commit().await?;

    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "run.created".into(),
        payload: json!({ "name": body.name, "test_count": test_count }),
    });

    Ok((
        StatusCode::CREATED,
        Json(RunCreated {
            id: run_id,
            name: body.name,
            project_id,
            test_count: test_count as usize,
        }),
    ))
}

pub(crate) async fn run_get(state: &AppState, id: Uuid) -> AppResult<Run> {
    fetch_one(
        &state.db,
        r#"
        SELECT id, project_id, name, description, build_label, status, plan_id, created_at,
               (SELECT COUNT(*) FROM tests t WHERE t.run_id = runs.id) AS test_count
        FROM runs WHERE id = $1
        "#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/runs/{id}", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Run", body = Run)))]
pub(crate) async fn get_run(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Run>> {
    let run = run_get(&state, id).await?;
    user.require_project(run.project_id)?;
    Ok(Json(run))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateRun {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub build_label: Option<String>,
}

#[utoipa::path(put, path = "/api/v1/runs/{id}", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = UpdateRun,
    responses((status = 200, description = "Updated", body = Run)))]
pub(crate) async fn update_run(
    State(state): State<AppState>,
    user: RunsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateRun>,
) -> AppResult<Json<Run>> {
    let status = body.status.as_deref();
    let mut tx = state.db.begin().await?;
    let project_id: Option<Uuid> =
        sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(project_id) = project_id else {
        return Err(AppError::NotFound);
    };
    user.require_project(project_id)?;
    let n = sqlx::query(
        r#"
        UPDATE runs SET
          name = COALESCE($2, name),
          description = COALESCE($3, description),
          status = COALESCE($4, status),
          build_label = COALESCE($5, build_label),
          closed_at = CASE WHEN $4 = 'closed' THEN now() ELSE closed_at END
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.description.as_deref())
    .bind(status)
    .bind(body.build_label.as_deref())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    let enqueued = if status == Some("closed") {
        jobs::enqueue_triage(&mut *tx, id).await?
    } else {
        None
    };
    tx.commit().await?;

    if status == Some("closed") {
        match enqueued {
            Some(job_id) => tracing::info!(run_id = %id, %job_id, "enqueued triage job"),
            None => tracing::info!(run_id = %id, "triage job already pending or running"),
        }
        let payload = json!({ "run_id": id, "status": "closed" });
        let _ = state.run_events.send(RunEvent {
            run_id: id,
            kind: "run.updated".into(),
            payload: payload.clone(),
        });
        enqueue_event_best_effort(&state.db, project_id, "run.updated", payload).await;
    }
    Ok(Json(run_get(&state, id).await?))
}

#[utoipa::path(get, path = "/api/v1/runs/{id}/events", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Server-sent event stream (text/event-stream) of run events")))]
pub(crate) async fn run_events_sse(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    user.require_owned(&state.db, Owned::Run, id).await?;

    let rx = state.run_events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |msg| {
        let run_id = id;
        async move {
            match msg {
                Ok(ev) if ev.run_id == run_id => {
                    let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                    Some(Ok(Event::default().event(&ev.kind).data(data)))
                }
                _ => None,
            }
        }
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[utoipa::path(get, path = "/api/v1/runs/{id}/tests", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Run id"), ListQuery),
    responses((status = 200, description = "Tests in run", body = Page<TestInRun>)))]
pub(crate) async fn list_tests(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<TestInRun>>> {
    user.require_owned(&state.db, Owned::Run, id).await?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"
            SELECT t.id, t.case_id, c.external_key, t.latest_status, t.assignee_id, t.position, t.run_id
            FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1
            ORDER BY t.position
            LIMIT $2 OFFSET $3
            "#,
            "SELECT count(*) FROM tests WHERE run_id = $1",
            id,
            q,
        )
        .await?,
    ))
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterRecord {
    pub id: Uuid,
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub signature: String,
    pub size: i32,
    pub representative_result_id: Option<Uuid>,
    pub representative_text: String,
    /// Data-only flake summary. Never gates CI.
    #[sqlx(json)]
    pub flake_stats: FlakeStats,
    pub created_at: chrono::DateTime<Utc>,
    /// Human override if present, else non-shadow model label.
    pub effective_label: Option<Label>,
    pub label_source: Option<LabelSource>,
    pub label_confidence: Option<f64>,
    pub suggested_action: Option<SuggestedAction>,
    #[sqlx(json(nullable))]
    pub label_evidence: Option<Vec<String>>,
    pub label_rationale: Option<String>,
    pub label_model: Option<String>,
    /// `labeled`, `pending`, or `shadow` (model-only prediction hidden from default).
    pub label_status: LabelStatus,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterMemberRecord {
    pub result_id: Uuid,
    pub test_id: Uuid,
    pub case_title: String,
    pub external_key: String,
    pub status: String,
    pub attempt: Option<i32>,
    pub error_signature: Option<String>,
    #[sqlx(json(nullable))]
    pub raw_failure: Option<RawFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(json(nullable))]
    pub visual: Option<crate::visual::VisualTriage>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterArtifactRef {
    pub id: Uuid,
    pub result_id: Uuid,
    pub kind: String,
    pub filename: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterDefect {
    pub id: Uuid,
    pub cluster_id: Uuid,
    pub url: String,
    pub title: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct QuarantineSuggestion {
    pub id: Uuid,
    pub cluster_id: Uuid,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterDefectSuggestion {
    pub id: Uuid,
    pub cluster_id: Uuid,
    pub url: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ClusterDetail {
    pub cluster: ClusterRecord,
    pub members: Vec<ClusterMemberRecord>,
    pub artifacts: Vec<ClusterArtifactRef>,
    pub defect: Option<ClusterDefect>,
    /// Latest MCP/agent draft defect URL; person records `defect` to approve.
    pub defect_suggestion: Option<ClusterDefectSuggestion>,
    /// Latest MCP/agent draft quarantine note (not CI-effective).
    pub quarantine: Option<QuarantineSuggestion>,
    /// Active human-approved quarantine entries for this cluster's cases/signature.
    pub quarantines: Vec<crate::quarantine::QuarantineRecord>,
}

/// Shared URL check for approved defects and draft suggestions.
/// Absolute `http`/`https` only — rejects `javascript:`, `data:`, relatives, etc.
pub(crate) fn defect_url(url: &str) -> AppResult<&str> {
    let url = url.trim();
    if url.is_empty() {
        return Err(AppError::BadRequest("url is required".into()));
    }
    let parsed = url::Url::parse(url)
        .map_err(|e| AppError::BadRequest(format!("invalid defect url: {e}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "defect url must use http or https".into(),
        ));
    }
    Ok(url)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct OverrideClusterLabel {
    pub label: Label,
    #[serde(default)]
    pub rationale: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct OverrideClusterLabelResponse {
    pub label_id: Uuid,
    pub cluster_id: Uuid,
    pub label: Label,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreateClusterDefect {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreateClusterQuarantine {
    #[serde(default)]
    pub reason: String,
    pub expires_at: DateTime<Utc>,
    pub owner_id: Uuid,
}

/// Winning label row: human > non-shadow model > shadow.
const CLUSTER_SELECT: &str = r#"
    SELECT c.id, c.run_id, c.project_id, c.signature, c.size,
           c.representative_result_id, c.representative_text, c.flake_stats, c.created_at,
           l.effective_label, l.label_source, l.label_confidence, l.suggested_action,
           l.label_evidence, l.label_rationale, l.label_model,
           COALESCE(l.label_status, 'pending') AS label_status
    FROM result_clusters c
    LEFT JOIN LATERAL (
        SELECT
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow)
               THEN label END AS effective_label,
          CASE WHEN source = 'human' THEN 'human'
               WHEN source = 'model' AND NOT shadow THEN 'model' END AS label_source,
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow)
               THEN confidence END AS label_confidence,
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow)
               THEN suggested_action END AS suggested_action,
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow)
               THEN evidence END AS label_evidence,
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow)
               THEN rationale END AS label_rationale,
          CASE WHEN source = 'model' AND NOT shadow THEN model END AS label_model,
          CASE WHEN source = 'human' OR (source = 'model' AND NOT shadow) THEN 'labeled'
               WHEN source = 'model' AND shadow THEN 'shadow'
               ELSE 'pending' END AS label_status
        FROM cluster_labels
        WHERE cluster_id = c.id
        ORDER BY
          CASE WHEN source = 'human' THEN 0
               WHEN source = 'model' AND NOT shadow THEN 1
               ELSE 2 END,
          created_at DESC
        LIMIT 1
    ) l ON TRUE
"#;

pub(crate) async fn clusters_list(
    state: &AppState,
    run_id: Uuid,
    q: ListQuery,
) -> AppResult<Page<ClusterRecord>> {
    if sqlx::query_scalar::<_, Uuid>("SELECT id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let (limit, offset) = q.bounds();
    let items = sqlx::query_as::<_, ClusterRecord>(&format!(
        "{CLUSTER_SELECT} WHERE c.run_id = $1 ORDER BY c.size DESC, c.signature LIMIT $2 OFFSET $3"
    ))
    .bind(run_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
        .bind(run_id)
        .fetch_one(&state.db)
        .await?;
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

const FLAKY_WHERE: &str = r#"
    c.project_id = $1
    AND COALESCE((c.flake_stats->>'is_flaky_candidate')::boolean, false)
"#;

/// Flaky-candidate clusters for a project (bounded).
pub(crate) async fn flaky_clusters(
    state: &AppState,
    project_id: Uuid,
    q: ListQuery,
) -> AppResult<Page<ClusterRecord>> {
    let (limit, offset) = q.bounds();
    let items = sqlx::query_as::<_, ClusterRecord>(&format!(
        "{CLUSTER_SELECT}
         WHERE {FLAKY_WHERE}
         ORDER BY c.created_at DESC, c.signature
         LIMIT $2 OFFSET $3"
    ))
    .bind(project_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM result_clusters c WHERE {FLAKY_WHERE}"
    ))
    .bind(project_id)
    .fetch_one(&state.db)
    .await?;
    Ok(Page {
        items,
        total,
        limit,
        offset,
    })
}

#[utoipa::path(get, path = "/api/v1/runs/{id}/clusters", tag = "triage", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Run id"), ListQuery),
    responses( (status = 200, description = "Clusters for the run", body = Page<ClusterRecord>), (status = 404, description = "Run not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn list_run_clusters(
    State(state): State<AppState>,
    user: CasesView,
    Path(run_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<ClusterRecord>>> {
    user.require_owned(&state.db, Owned::Run, run_id).await?;
    Ok(Json(clusters_list(&state, run_id, q).await?))
}

#[utoipa::path(get, path = "/api/v1/clusters/{id}", tag = "triage", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Cluster id")),
    responses( (status = 200, description = "Cluster with members", body = ClusterDetail), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn get_cluster(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ClusterDetail>> {
    user.require_owned(&state.db, Owned::Cluster, id).await?;
    let Some(cluster) =
        sqlx::query_as::<_, ClusterRecord>(&format!("{CLUSTER_SELECT} WHERE c.id = $1"))
            .bind(id)
            .fetch_optional(&state.db)
            .await?
    else {
        return Err(AppError::NotFound);
    };
    let members: Vec<ClusterMemberRecord> = sqlx::query_as(&format!(
        r#"
        SELECT r.id AS result_id, r.test_id, c.title AS case_title, c.external_key,
               r.status, r.attempt, r.error_signature, r.raw_failure,
               {visual} AS visual
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        JOIN cases c ON c.id = t.case_id
        LEFT JOIN result_visual_triage v ON v.result_id = r.id
        WHERE m.cluster_id = $1
        ORDER BY r.created_at, r.id
        "#,
        visual = crate::visual::VISUAL_JSON_SELECT,
    ))
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let artifacts = sqlx::query_as::<_, ClusterArtifactRef>(
        r#"
        SELECT a.id, a.result_id, a.kind, a.filename
        FROM result_artifacts a
        JOIN result_cluster_members m ON m.result_id = a.result_id
        WHERE m.cluster_id = $1
        ORDER BY a.created_at, a.id
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let defect = sqlx::query_as::<_, ClusterDefect>(
        "SELECT id, cluster_id, url, title, created_by, created_at FROM result_defects WHERE cluster_id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let defect_suggestion = sqlx::query_as::<_, ClusterDefectSuggestion>(
        r#"
        SELECT id, cluster_id, url, title, created_at
        FROM cluster_defect_suggestions
        WHERE cluster_id = $1
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let quarantine = sqlx::query_as::<_, QuarantineSuggestion>(
        r#"
        SELECT id, cluster_id, reason, created_at
        FROM cluster_quarantine_suggestions
        WHERE cluster_id = $1
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let quarantines = crate::quarantine::active_for_cluster(&state.db, id).await?;
    Ok(Json(ClusterDetail {
        cluster,
        members,
        artifacts,
        defect,
        defect_suggestion,
        quarantine,
        quarantines,
    }))
}

pub use crate::embeddings::SimilarCluster;

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct SimilarQuery {
    /// Max neighbors to return (clamped to 1..=50 in the query).
    #[serde(default = "default_similar_limit")]
    pub limit: i64,
}

fn default_similar_limit() -> i64 {
    10
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SimilarClustersResponse {
    pub items: Vec<SimilarCluster>,
    /// `true` when AI is off: no embeddings are written and search is disabled.
    pub disabled: bool,
}

/// Shared by HTTP and MCP. Missing cluster → 404. AI off → empty items + `disabled: true`.
pub async fn similar_list(
    state: &AppState,
    cluster_id: Uuid,
    limit: i64,
) -> AppResult<SimilarClustersResponse> {
    let Some(items) = crate::embeddings::similar_clusters(&state.db, cluster_id, limit).await?
    else {
        return Err(AppError::NotFound);
    };
    Ok(SimilarClustersResponse {
        items,
        disabled: !state.config.ai.enabled,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/clusters/{id}/similar",
    tag = "triage",
    security(("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Cluster id"),
        SimilarQuery
    ),
    responses(
        (status = 200, description = "Nearest clusters in the project (suggestions only)", body = SimilarClustersResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn list_similar_clusters(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<SimilarQuery>,
) -> AppResult<Json<SimilarClustersResponse>> {
    user.require_owned(&state.db, Owned::Cluster, id).await?;
    Ok(Json(similar_list(&state, id, q.limit).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/clusters/{id}/override",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Cluster id")),
    request_body = OverrideClusterLabel,
    responses(
        (status = 200, description = "Override stored", body = OverrideClusterLabelResponse),
        (status = 400, description = "Invalid label", body = crate::error::ErrorBody),
        (status = 404, description = "Not found", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn override_cluster_label(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<OverrideClusterLabel>,
) -> AppResult<Json<OverrideClusterLabelResponse>> {
    user.require_owned(&state.db, Owned::Cluster, id).await?;
    let label_id =
        labeling::override_label(&state.db, id, user.id, body.label, &body.rationale).await?;
    Ok(Json(OverrideClusterLabelResponse {
        label_id,
        cluster_id: id,
        label: body.label,
    }))
}

/// Draft defect proposal (MCP). Does not write `result_defects`.
pub async fn suggest_defect(
    state: &AppState,
    actor_id: Uuid,
    cluster_id: Uuid,
    url: &str,
    title: &str,
) -> AppResult<ClusterDefectSuggestion> {
    let url = defect_url(url)?;
    let mut tx = state.db.begin().await?;
    let project_id = project_of(&mut *tx, Owned::Cluster, cluster_id).await?;
    let suggestion = sqlx::query_as::<_, ClusterDefectSuggestion>(
        r#"
        INSERT INTO cluster_defect_suggestions (cluster_id, url, title, created_by)
        VALUES ($1, $2, $3, $4)
        RETURNING id, cluster_id, url, title, created_at
        "#,
    )
    .bind(cluster_id)
    .bind(url)
    .bind(title.trim())
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    crate::audit::insert_event(
        &mut *tx,
        Some(actor_id),
        labeling::DEFECT_SUGGEST_ACTION,
        "cluster",
        cluster_id,
        Some(project_id),
        json!({
            "suggestion_id": suggestion.id,
            "url": suggestion.url,
            "title": suggestion.title,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(suggestion)
}

struct NewDefect<'a> {
    cluster_id: Uuid,
    project_id: Uuid,
    actor_id: Uuid,
    url: &'a str,
    title: &'a str,
    audit_action: &'a str,
    meta: Value,
}

async fn insert_cluster_defect(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    d: NewDefect<'_>,
) -> AppResult<ClusterDefect> {
    let inserted = sqlx::query_as::<_, ClusterDefect>(
        r#"
        INSERT INTO result_defects (cluster_id, url, title, created_by)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (cluster_id) DO NOTHING
        RETURNING id, cluster_id, url, title, created_by, created_at
        "#,
    )
    .bind(d.cluster_id)
    .bind(d.url)
    .bind(d.title)
    .bind(d.actor_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(defect) = inserted else {
        return Err(AppError::Conflict(
            "a defect already exists for this cluster".into(),
        ));
    };
    let mut payload = d.meta;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("defect_id".into(), json!(defect.id));
        obj.insert("url".into(), json!(defect.url));
        obj.insert("title".into(), json!(defect.title));
    }
    crate::audit::insert_event(
        &mut **tx,
        Some(d.actor_id),
        d.audit_action,
        "cluster",
        d.cluster_id,
        Some(d.project_id),
        payload,
    )
    .await?;
    Ok(defect)
}

#[utoipa::path(
    post,
    path = "/api/v1/clusters/{id}/defects",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Cluster id")),
    request_body = CreateClusterDefect,
    responses(
        (status = 201, description = "Defect recorded", body = ClusterDefect),
        (status = 404, description = "Not found", body = crate::error::ErrorBody),
        (status = 409, description = "Defect already exists", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn create_cluster_defect(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateClusterDefect>,
) -> AppResult<(StatusCode, Json<ClusterDefect>)> {
    let project_id = user.require_owned(&state.db, Owned::Cluster, id).await?;
    let url = defect_url(&body.url)?;
    let mut tx = state.db.begin().await?;
    let defect = insert_cluster_defect(
        &mut tx,
        NewDefect {
            cluster_id: id,
            project_id,
            actor_id: user.id,
            url,
            title: body.title.trim(),
            audit_action: labeling::DEFECT_CREATE_ACTION,
            meta: json!({}),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(defect)))
}

#[utoipa::path(
    post,
    path = "/api/v1/clusters/{id}/defects/github",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Cluster id")),
    responses(
        (status = 201, description = "GitHub issue created and recorded", body = ClusterDefect),
        (status = 400, description = "GitHub integration not configured", body = crate::error::ErrorBody),
        (status = 404, description = "Not found", body = crate::error::ErrorBody),
        (status = 409, description = "Defect already exists", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn create_cluster_defect_github(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<(StatusCode, Json<ClusterDefect>)> {
    let project_id = user.require_owned(&state.db, Owned::Cluster, id).await?;
    let Some(token) = state.config.github_token.as_deref() else {
        return Err(AppError::BadRequest(
            "GitHub integration is not configured (set SUITRUN_GITHUB_TOKEN)".into(),
        ));
    };
    let github_repo: String = sqlx::query_scalar("SELECT github_repo FROM projects WHERE id = $1")
        .bind(project_id)
        .fetch_one(&state.db)
        .await?;
    let (owner, repo) = crate::github::parse_repo(&github_repo)?;

    // Hold the cluster row across the duplicate check, outbound GitHub call, and
    // defect insert so concurrent clicks serialize (#112 exactly-one).
    let mut tx = state.db.begin().await?;

    #[derive(sqlx::FromRow)]
    struct ClusterBits {
        run_id: Uuid,
        signature: String,
        representative_text: String,
        flake_stats: sqlx::types::Json<Value>,
    }
    let cluster = sqlx::query_as::<_, ClusterBits>(
        r#"
        SELECT run_id, signature, representative_text, flake_stats
        FROM result_clusters WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;

    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM result_defects WHERE cluster_id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if existing.is_some() {
        return Err(AppError::Conflict(
            "a defect already exists for this cluster".into(),
        ));
    }

    let case_key_total: i64 = sqlx::query_scalar(
        r#"
        SELECT count(DISTINCT c.external_key)
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        JOIN cases c ON c.id = t.case_id
        WHERE m.cluster_id = $1
        "#,
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let case_keys: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT c.external_key
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        JOIN cases c ON c.id = t.case_id
        WHERE m.cluster_id = $1
        ORDER BY c.external_key
        LIMIT $2
        "#,
    )
    .bind(id)
    .bind(crate::github::MAX_CASES as i64)
    .fetch_all(&mut *tx)
    .await?;

    let title = {
        let sig = cluster.signature.trim();
        let short = if sig.chars().count() > 72 {
            let t: String = sig.chars().take(71).collect();
            format!("{t}…")
        } else {
            sig.to_string()
        };
        format!("Suitrun failure: {short}")
    };
    let body = crate::github::issue_markdown(
        cluster.run_id,
        id,
        state.config.public_url.as_deref(),
        &cluster.representative_text,
        &case_keys,
        case_key_total as usize,
        &cluster.flake_stats.0,
    );
    let issue =
        crate::github::create_issue(&state.github_api_base, token, &owner, &repo, &title, &body)
            .await?;

    let defect = insert_cluster_defect(
        &mut tx,
        NewDefect {
            cluster_id: id,
            project_id,
            actor_id: user.id,
            url: &issue.html_url,
            title: &issue.title,
            audit_action: labeling::DEFECT_GITHUB_ACTION,
            meta: json!({ "github_number": issue.number }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(defect)))
}

/// Quarantine recommendation only — never skips or changes result status.
pub async fn suggest_quarantine(
    state: &AppState,
    actor_id: Uuid,
    cluster_id: Uuid,
    reason: &str,
) -> AppResult<QuarantineSuggestion> {
    let mut tx = state.db.begin().await?;
    let project_id = project_of(&mut *tx, Owned::Cluster, cluster_id).await?;
    let suggestion = sqlx::query_as::<_, QuarantineSuggestion>(
        r#"
        INSERT INTO cluster_quarantine_suggestions (cluster_id, reason, created_by)
        VALUES ($1, $2, $3)
        RETURNING id, cluster_id, reason, created_at
        "#,
    )
    .bind(cluster_id)
    .bind(reason.trim())
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    crate::audit::insert_event(
        &mut *tx,
        Some(actor_id),
        labeling::QUARANTINE_SUGGEST_ACTION,
        "cluster",
        cluster_id,
        Some(project_id),
        json!({
            "suggestion_id": suggestion.id,
            "reason": suggestion.reason,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(suggestion)
}

#[utoipa::path(
    post,
    path = "/api/v1/clusters/{id}/quarantine",
    tag = "triage",
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Cluster id")),
    request_body = CreateClusterQuarantine,
    responses(
        (status = 201, description = "Approved quarantine entries", body = Vec<crate::quarantine::QuarantineRecord>),
        (status = 400, description = "Invalid expiry", body = crate::error::ErrorBody),
        (status = 404, description = "Not found", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn create_cluster_quarantine(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateClusterQuarantine>,
) -> AppResult<(StatusCode, Json<Vec<crate::quarantine::QuarantineRecord>>)> {
    user.require_owned(&state.db, Owned::Cluster, id).await?;
    let rows = crate::quarantine::create_for_cluster(
        &state.db,
        user.id,
        id,
        &body.reason,
        body.owner_id,
        body.expires_at,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(rows)))
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GoldExportQuery {
    /// Only labels created at or after this time (RFC3339 or `YYYY-MM-DD` UTC midnight).
    #[serde(default)]
    pub since: Option<String>,
    /// Max lines (default 1000, max 5000). Non-integer or `<= 0` → structured 400.
    #[serde(default)]
    pub limit: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{project_id}/triage/gold.jsonl",
    tag = "triage",
    security(("bearer" = [])),
    params(
        ("project_id" = Uuid, Path, description = "Project id"),
        GoldExportQuery
    ),
    responses(
        (status = 200, description = "NDJSON gold lines (empty body when none)", content_type = "application/x-ndjson"),
        (status = 400, description = "Invalid since or limit", body = crate::error::ErrorBody),
        (status = 403, description = "Forbidden", body = crate::error::ErrorBody),
        (status = 404, description = "Project not found", body = crate::error::ErrorBody)
    )
)]
pub(crate) async fn export_triage_gold(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<GoldExportQuery>,
) -> AppResult<Response> {
    user.require_project(project_id)?;
    crate::api::projects::load_project(&state, project_id).await?;
    let since = match q.since.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(gold::parse_since(raw)?),
        None => None,
    };
    let limit = gold::resolve_export_limit(q.limit.as_deref())?;
    let body = gold::export_project_jsonl(&state.db, project_id, since, limit).await?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .body(Body::from(body))
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!("gold response: {e}")))
}
