use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    routing::get,
    Json, Router,
};
use chrono::Utc;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use super::common::{clamp_limit, ListQuery};
use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    jobs,
    state::{AppState, RunEvent},
    webhooks::spawn_deliver_event,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{project_id}/runs",
            get(list_runs).post(create_run),
        )
        .route("/runs/{id}", get(get_run).put(update_run))
        .route("/runs/{id}/events", get(run_events_sse))
        .route("/runs/{id}/tests", get(list_tests))
}

#[derive(Debug, Deserialize)]
struct CreateRun {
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

pub(crate) async fn list_runs_json(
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

async fn list_runs(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    Ok(Json(list_runs_json(&state, project_id, q).await?))
}

async fn create_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRun>,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("runs.manage")?;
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

pub(crate) async fn get_run_json(state: &AppState, id: Uuid) -> AppResult<Value> {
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

async fn get_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
    Ok(Json(get_run_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
struct UpdateRun {
    name: Option<String>,
    description: Option<String>,
    status: Option<String>,
    build_label: Option<String>,
}

async fn update_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateRun>,
) -> AppResult<Json<Value>> {
    user.require("runs.manage")?;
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
    Ok(Json(get_run_json(&state, id).await?))
}

async fn run_events_sse(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    user.require("cases.view")?;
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

async fn list_tests(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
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


