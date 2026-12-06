use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::AppResult,
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{project_id}/reports/summary",
            get(report_summary),
        )
        .route("/runs/{id}/reports/summary", get(run_report_summary))
}

async fn report_summary(
    State(state): State<AppState>,
    user: AuthUser,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("reports.view")?;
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

async fn run_report_summary(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    user.require("reports.view")?;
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


