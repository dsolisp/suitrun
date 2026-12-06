use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::AppResult,
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/search", get(search))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    project_id: Option<Uuid>,
}

async fn search(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<Value>> {
    user.require("cases.view")?;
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


