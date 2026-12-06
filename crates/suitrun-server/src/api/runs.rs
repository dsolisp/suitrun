use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, RunsManage};
use axum::response::sse::{Event, KeepAlive, Sse};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;

use crate::jobs;
use crate::labeling;
use crate::state::RunEvent;
use crate::webhooks::enqueue_event_best_effort;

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
    _user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Run>>> {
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

async fn run_get(state: &AppState, id: Uuid) -> AppResult<Run> {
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
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Run>> {
    Ok(Json(run_get(&state, id).await?))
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
    _user: RunsManage,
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
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM runs WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }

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
    _user: CasesView,
    Path(id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<TestInRun>>> {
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
    pub flake_stats: serde_json::Value,
    pub created_at: chrono::DateTime<Utc>,
    /// Human override if present, else non-shadow model label.
    pub effective_label: Option<String>,
    pub label_source: Option<String>,
    pub label_confidence: Option<f64>,
    pub suggested_action: Option<String>,
    pub label_evidence: Option<serde_json::Value>,
    pub label_rationale: Option<String>,
    pub label_model: Option<String>,
    /// `labeled`, `pending`, or `shadow` (model-only prediction hidden from default).
    pub label_status: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ClusterMemberRecord {
    pub result_id: Uuid,
    pub test_id: Uuid,
    pub case_title: String,
    pub status: String,
    pub attempt: Option<i32>,
    pub error_signature: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ClusterDetail {
    pub cluster: ClusterRecord,
    pub members: Vec<ClusterMemberRecord>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct OverrideClusterLabel {
    pub label: String,
    #[serde(default)]
    pub rationale: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct OverrideClusterLabelResponse {
    pub label_id: Uuid,
    pub cluster_id: Uuid,
    pub label: String,
}

/// Shared SELECT that resolves human override over non-shadow model labels.
const CLUSTER_SELECT: &str = r#"
    SELECT c.id, c.run_id, c.project_id, c.signature, c.size,
           c.representative_result_id, c.representative_text, c.flake_stats, c.created_at,
           COALESCE(h.label, m.label) AS effective_label,
           CASE
             WHEN h.label IS NOT NULL THEN 'human'
             WHEN m.label IS NOT NULL THEN 'model'
             ELSE NULL
           END AS label_source,
           COALESCE(h.confidence, m.confidence) AS label_confidence,
           COALESCE(h.suggested_action, m.suggested_action) AS suggested_action,
           COALESCE(h.evidence, m.evidence) AS label_evidence,
           COALESCE(h.rationale, m.rationale) AS label_rationale,
           m.model AS label_model,
           CASE
             WHEN h.label IS NOT NULL OR m.label IS NOT NULL THEN 'labeled'
             WHEN s.label IS NOT NULL THEN 'shadow'
             ELSE 'pending'
           END AS label_status
    FROM result_clusters c
    LEFT JOIN LATERAL (
        SELECT label, confidence, suggested_action, evidence, rationale
        FROM cluster_labels
        WHERE cluster_id = c.id AND source = 'human'
        ORDER BY created_at DESC LIMIT 1
    ) h ON TRUE
    LEFT JOIN LATERAL (
        SELECT label, confidence, suggested_action, evidence, rationale, model
        FROM cluster_labels
        WHERE cluster_id = c.id AND source = 'model' AND NOT shadow
        ORDER BY created_at DESC LIMIT 1
    ) m ON TRUE
    LEFT JOIN LATERAL (
        SELECT label
        FROM cluster_labels
        WHERE cluster_id = c.id AND source = 'model' AND shadow
        ORDER BY created_at DESC LIMIT 1
    ) s ON TRUE
"#;

#[utoipa::path(get, path = "/api/v1/runs/{id}/clusters", tag = "triage", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Run id"), ListQuery),
    responses( (status = 200, description = "Clusters for the run", body = Page<ClusterRecord>), (status = 404, description = "Run not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn list_run_clusters(
    State(state): State<AppState>,
    _user: CasesView,
    Path(run_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<ClusterRecord>>> {
    if sqlx::query_scalar::<_, Uuid>("SELECT id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"
            SELECT c.id, c.run_id, c.project_id, c.signature, c.size,
                   c.representative_result_id, c.representative_text, c.flake_stats, c.created_at,
                   COALESCE(h.label, m.label) AS effective_label,
                   CASE
                     WHEN h.label IS NOT NULL THEN 'human'
                     WHEN m.label IS NOT NULL THEN 'model'
                     ELSE NULL
                   END AS label_source,
                   COALESCE(h.confidence, m.confidence) AS label_confidence,
                   COALESCE(h.suggested_action, m.suggested_action) AS suggested_action,
                   COALESCE(h.evidence, m.evidence) AS label_evidence,
                   COALESCE(h.rationale, m.rationale) AS label_rationale,
                   m.model AS label_model,
                   CASE
                     WHEN h.label IS NOT NULL OR m.label IS NOT NULL THEN 'labeled'
                     WHEN s.label IS NOT NULL THEN 'shadow'
                     ELSE 'pending'
                   END AS label_status
            FROM result_clusters c
            LEFT JOIN LATERAL (
                SELECT label, confidence, suggested_action, evidence, rationale
                FROM cluster_labels
                WHERE cluster_id = c.id AND source = 'human'
                ORDER BY created_at DESC LIMIT 1
            ) h ON TRUE
            LEFT JOIN LATERAL (
                SELECT label, confidence, suggested_action, evidence, rationale, model
                FROM cluster_labels
                WHERE cluster_id = c.id AND source = 'model' AND NOT shadow
                ORDER BY created_at DESC LIMIT 1
            ) m ON TRUE
            LEFT JOIN LATERAL (
                SELECT label
                FROM cluster_labels
                WHERE cluster_id = c.id AND source = 'model' AND shadow
                ORDER BY created_at DESC LIMIT 1
            ) s ON TRUE
            WHERE c.run_id = $1
            ORDER BY c.size DESC, c.signature
            LIMIT $2 OFFSET $3
            "#,
            "SELECT count(*) FROM result_clusters WHERE run_id = $1",
            run_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/clusters/{id}", tag = "triage", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Cluster id")),
    responses( (status = 200, description = "Cluster with members", body = ClusterDetail), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn get_cluster(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ClusterDetail>> {
    let Some(cluster) =
        sqlx::query_as::<_, ClusterRecord>(&format!("{CLUSTER_SELECT} WHERE c.id = $1"))
            .bind(id)
            .fetch_optional(&state.db)
            .await?
    else {
        return Err(AppError::NotFound);
    };
    let members = sqlx::query_as::<_, ClusterMemberRecord>(
        r#"
        SELECT r.id AS result_id, r.test_id, c.title AS case_title,
               r.status, r.attempt, r.error_signature
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        JOIN cases c ON c.id = t.case_id
        WHERE m.cluster_id = $1
        ORDER BY r.created_at, r.id
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(ClusterDetail { cluster, members }))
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
    match labeling::override_label(&state.db, id, user.id, &body.label, &body.rationale).await {
        Ok((label_id, _)) => Ok(Json(OverrideClusterLabelResponse {
            label_id,
            cluster_id: id,
            label: body.label,
        })),
        Err(msg) if msg == "not_found" => Err(AppError::NotFound),
        Err(msg) => Err(AppError::BadRequest(msg)),
    }
}
