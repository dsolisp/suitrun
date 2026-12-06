use super::prelude::*;
use crate::auth::{CasesView, RunsManage};
use axum::response::sse::{Event, KeepAlive, Sse};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;

use super::{clamp_limit, ListQuery};
use crate::jobs;
use crate::state::RunEvent;
use crate::webhooks::spawn_deliver_event;

#[derive(Debug, Deserialize)]
pub(crate) struct CreateRun {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    build_label: String,
    plan_id: Option<Uuid>,
    milestone_id: Option<Uuid>,
    #[serde(default)]
    case_ids: Vec<Uuid>,
    #[serde(default)]
    folder_id: Option<Uuid>,
    #[serde(default)]
    include_all: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct RunListItem {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    pub build_label: String,
    pub plan_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub project_id: Uuid,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Run {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub description: String,
    pub build_label: String,
    pub status: String,
    pub plan_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub test_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct RunRow {
    id: Uuid,
    project_id: Uuid,
    name: String,
    description: String,
    build_label: String,
    status: String,
    plan_id: Option<Uuid>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RunCreated {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
    pub test_count: usize,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct TestInRun {
    pub id: Uuid,
    pub case_id: Uuid,
    pub external_key: String,
    pub latest_status: String,
    pub assignee_id: Option<Uuid>,
    pub position: i32,
    pub run_id: Uuid,
}

#[derive(Debug, sqlx::FromRow)]
struct CaseVersionRef {
    id: Uuid,
    current_version: i32,
}

pub(crate) async fn runs_list(
    state: &AppState,
    project_id: Uuid,
    q: ListQuery,
) -> AppResult<Page<RunListItem>> {
    let limit = clamp_limit(q.limit);
    let offset = q.offset.max(0);
    let items = sqlx::query_as::<_, RunListItem>(
        r#"
            SELECT id, name, status, build_label, plan_id, created_at, project_id
            FROM runs WHERE project_id = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
    )
    .bind(project_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM runs WHERE project_id = $1")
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

pub(crate) async fn list_runs(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<RunListItem>>> {
    Ok(Json(runs_list(&state, project_id, q).await?))
}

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

    let case_rows: Vec<(Uuid, Uuid)> = if !body.case_ids.is_empty() {
        let mut out = Vec::new();
        for case_id in &body.case_ids {
            let row: Option<CaseVersionRef> = sqlx::query_as(
                "SELECT id, current_version FROM cases WHERE id = $1 AND project_id = $2",
            )
            .bind(case_id)
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(cvr) = row {
                let version_id: Uuid = sqlx::query_scalar(
                    "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
                )
                .bind(cvr.id)
                .bind(cvr.current_version)
                .fetch_one(&mut *tx)
                .await?;
                out.push((cvr.id, version_id));
            }
        }
        out
    } else {
        let cases: Vec<CaseVersionRef> = if let Some(folder_id) = body.folder_id {
            sqlx::query_as(
                "SELECT id, current_version FROM cases WHERE project_id = $1 AND folder_id = $2",
            )
            .bind(project_id)
            .bind(folder_id)
            .fetch_all(&mut *tx)
            .await?
        } else if body.include_all {
            sqlx::query_as("SELECT id, current_version FROM cases WHERE project_id = $1")
                .bind(project_id)
                .fetch_all(&mut *tx)
                .await?
        } else {
            Vec::new()
        };
        let mut out = Vec::new();
        for cvr in cases {
            let version_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
            )
            .bind(cvr.id)
            .bind(cvr.current_version)
            .fetch_one(&mut *tx)
            .await?;
            out.push((cvr.id, version_id));
        }
        out
    };

    for (pos, (case_id, case_version_id)) in case_rows.iter().enumerate() {
        sqlx::query(
            r#"
            INSERT INTO tests (run_id, case_id, case_version_id, position)
            VALUES ($1, $2, $3, $4)
            "#,
        )
        .bind(run_id)
        .bind(case_id)
        .bind(case_version_id)
        .bind(pos as i32)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "run.created".into(),
        payload: json!({ "name": body.name, "test_count": case_rows.len() }),
    });

    Ok((
        StatusCode::CREATED,
        Json(RunCreated {
            id: run_id,
            name: body.name,
            project_id,
            test_count: case_rows.len(),
        }),
    ))
}

async fn run_get(state: &AppState, id: Uuid) -> AppResult<Run> {
    let row: Option<RunRow> = sqlx::query_as(
        r#"
            SELECT id, project_id, name, description, build_label, status, plan_id, created_at
            FROM runs WHERE id = $1
            "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        return Err(AppError::NotFound);
    };
    let test_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tests WHERE run_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok(Run {
        id: row.id,
        project_id: row.project_id,
        name: row.name,
        description: row.description,
        build_label: row.build_label,
        status: row.status,
        plan_id: row.plan_id,
        created_at: row.created_at,
        test_count,
    })
}

pub(crate) async fn get_run(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Run>> {
    Ok(Json(run_get(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateRun {
    name: Option<String>,
    description: Option<String>,
    status: Option<String>,
    build_label: Option<String>,
}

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
    // `run.updated` also fires on every result ingest, which is not "run complete".
    // The close request is the trigger. A second close while the job is still
    // pending or running inserts nothing.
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
        spawn_deliver_event(state.clone(), project_id, "run.updated", payload);
    }
    Ok(Json(run_get(&state, id).await?))
}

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

pub(crate) async fn list_tests(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<TestInRun>>> {
    let rows = sqlx::query_as::<_, TestInRun>(
        r#"
        SELECT t.id, t.case_id, c.external_key, t.latest_status, t.assignee_id, t.position, t.run_id
        FROM tests t
        JOIN cases c ON c.id = t.case_id
        WHERE t.run_id = $1
        ORDER BY t.position
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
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

pub(crate) async fn list_run_clusters(
    State(state): State<AppState>,
    _user: CasesView,
    Path(run_id): Path<Uuid>,
) -> AppResult<Json<Vec<ClusterRecord>>> {
    if sqlx::query_scalar::<_, Uuid>("SELECT id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let rows = sqlx::query_as::<_, ClusterRecord>(
        r#"
        SELECT id, run_id, project_id, signature, size, representative_result_id,
               representative_text, flake_stats, created_at
        FROM result_clusters WHERE run_id = $1
        ORDER BY size DESC, signature
        "#,
    )
    .bind(run_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

pub(crate) async fn get_cluster(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ClusterDetail>> {
    let Some(cluster) = sqlx::query_as::<_, ClusterRecord>(
        r#"
        SELECT id, run_id, project_id, signature, size, representative_result_id,
               representative_text, flake_stats, created_at
        FROM result_clusters WHERE id = $1
        "#,
    )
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
