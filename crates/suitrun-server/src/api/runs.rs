use super::prelude::*;
use crate::auth::{CasesView, RunsManage};
use axum::response::sse::{Event, KeepAlive, Sse};
use chrono::Utc;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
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

pub(crate) async fn runs_list(
    state: &AppState,
    project_id: Uuid,
    q: ListQuery,
) -> AppResult<Value> {
    let limit = clamp_limit(q.limit);
    let offset = q.offset.max(0);
    let rows: Vec<(
        Uuid,
        String,
        String,
        String,
        Option<Uuid>,
        chrono::DateTime<Utc>,
    )> = sqlx::query_as(
        r#"
            SELECT id, name, status, build_label, plan_id, created_at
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
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, status, build_label, plan_id, created_at)| {
            json!({
                "id": id, "name": name, "status": status, "build_label": build_label,
                "plan_id": plan_id, "created_at": created_at, "project_id": project_id
            })
        })
        .collect();
    Ok(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset
    }))
}

pub(crate) async fn list_runs(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    Ok(Json(runs_list(&state, project_id, q).await?))
}

pub(crate) async fn create_run(
    State(state): State<AppState>,
    user: RunsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRun>,
) -> AppResult<(StatusCode, Json<Value>)> {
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
            let row: Option<(Uuid, i32)> = sqlx::query_as(
                "SELECT id, current_version FROM cases WHERE id = $1 AND project_id = $2",
            )
            .bind(case_id)
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((cid, ver)) = row {
                let version_id: Uuid = sqlx::query_scalar(
                    "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
                )
                .bind(cid)
                .bind(ver)
                .fetch_one(&mut *tx)
                .await?;
                out.push((cid, version_id));
            }
        }
        out
    } else {
        let cases: Vec<(Uuid, i32)> = if let Some(folder_id) = body.folder_id {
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
        for (cid, ver) in cases {
            let version_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM case_versions WHERE case_id = $1 AND version = $2",
            )
            .bind(cid)
            .bind(ver)
            .fetch_one(&mut *tx)
            .await?;
            out.push((cid, version_id));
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
        Json(json!({
            "id": run_id,
            "name": body.name,
            "project_id": project_id,
            "test_count": case_rows.len()
        })),
    ))
}

async fn run_get(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(
        Uuid,
        Uuid,
        String,
        String,
        String,
        String,
        Option<Uuid>,
        chrono::DateTime<Utc>,
    )> = sqlx::query_as(
        r#"
            SELECT id, project_id, name, description, build_label, status, plan_id, created_at
            FROM runs WHERE id = $1
            "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, build_label, status, plan_id, created_at)) = row
    else {
        return Err(AppError::NotFound);
    };
    let test_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tests WHERE run_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok(json!({
        "id": id, "project_id": project_id, "name": name, "description": description,
        "build_label": build_label, "status": status, "plan_id": plan_id,
        "created_at": created_at, "test_count": test_count
    }))
}

pub(crate) async fn get_run(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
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
) -> AppResult<Json<Value>> {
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
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM runs WHERE id = $1")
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
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, Uuid, String, String, Option<Uuid>, i32)> = sqlx::query_as(
        r#"
        SELECT t.id, t.case_id, c.external_key, t.latest_status, t.assignee_id, t.position
        FROM tests t
        JOIN cases c ON c.id = t.case_id
        WHERE t.run_id = $1
        ORDER BY t.position
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(
            |(tid, case_id, external_key, latest_status, assignee_id, position)| {
                json!({
                    "id": tid, "case_id": case_id, "external_key": external_key,
                    "latest_status": latest_status, "assignee_id": assignee_id,
                    "position": position, "run_id": id
                })
            }
        )
        .collect::<Vec<_>>())))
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
