use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    state::{AppState, RunEvent},
    webhooks::spawn_deliver_event,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/tests/{id}/results", post(create_result))
        .route("/runs/{id}/results/bulk", post(bulk_ingest_results))
}

/// Failure payload as reported by the runner, separate from the human `comment`.
#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct RawFailure {
    /// Exception or assertion type, for example `AssertionError`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub failure_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
}

/// Stored result, including evidence columns added for triage.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ResultRecord {
    pub id: Uuid,
    pub test_id: Uuid,
    pub status: String,
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    pub reporter_id: Option<Uuid>,
    pub created_at: chrono::DateTime<Utc>,
    /// Normalized fingerprint. Null until clustering fills it, unless the client sent one.
    pub error_signature: Option<String>,
    /// Environment name.
    pub env: Option<String>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution; `0` is accepted.
    pub attempt: Option<i32>,
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ResultArtifactRecord {
    pub id: Uuid,
    pub result_id: Uuid,
    pub project_id: Uuid,
    pub kind: String,
    pub filename: String,
    pub content_type: String,
    pub byte_size: i64,
    pub sha256: String,
    pub uploaded_by: Option<Uuid>,
    pub created_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateResult {
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(default)]
    pub error_signature: Option<String>,
    /// Environment name. A formal environments table is deferred.
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(default)]
    pub attempt: Option<i32>,
    #[serde(default)]
    pub raw_failure: Option<RawFailure>,
}

struct EvidenceWrite {
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<serde_json::Value>,
}

fn blank_to_none(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn evidence_write(
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<&RawFailure>,
    status: &str,
) -> AppResult<EvidenceWrite> {
    if let Some(attempt) = attempt {
        if attempt < 0 {
            return Err(AppError::BadRequest(
                "attempt must be zero or a positive integer".into(),
            ));
        }
    }
    let redacted = raw_failure.map(crate::triage::redact_raw_failure);
    let mut signature = blank_to_none(error_signature);
    if signature.is_none() && status == "failed" {
        if let Some(raw) = redacted.as_ref() {
            signature = crate::triage::signature_from_raw(raw);
        }
    }
    let raw_failure = redacted
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| AppError::BadRequest(format!("raw_failure: {e}")))?;
    Ok(EvidenceWrite {
        error_signature: signature,
        env: blank_to_none(env),
        commit_sha: blank_to_none(commit_sha),
        branch: blank_to_none(branch),
        attempt,
        raw_failure,
    })
}

async fn create_result(
    State(state): State<AppState>,
    user: AuthUser,
    Path(test_id): Path<Uuid>,
    Json(body): Json<CreateResult>,
) -> AppResult<(StatusCode, Json<ResultRecord>)> {
    user.require("results.edit")?;
    let evidence = evidence_write(
        body.error_signature.clone(),
        body.env.clone(),
        body.commit_sha.clone(),
        body.branch.clone(),
        body.attempt,
        body.raw_failure.as_ref(),
        &body.status,
    )?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT t.run_id, r.project_id FROM tests t JOIN runs r ON r.id = t.run_id WHERE t.id = $1",
    )
    .bind(test_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((run_id, project_id)) = row else {
        return Err(AppError::NotFound);
    };

    let result_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO results (
            test_id, status, comment, elapsed_ms, reporter_id,
            error_signature, env, commit_sha, branch, attempt, raw_failure
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id
        "#,
    )
    .bind(test_id)
    .bind(&body.status)
    .bind(&body.comment)
    .bind(body.elapsed_ms)
    .bind(user.id)
    .bind(&evidence.error_signature)
    .bind(&evidence.env)
    .bind(&evidence.commit_sha)
    .bind(&evidence.branch)
    .bind(evidence.attempt)
    .bind(&evidence.raw_failure)
    .fetch_one(&state.db)
    .await?;

    sqlx::query("UPDATE tests SET latest_status = $2 WHERE id = $1")
        .bind(test_id)
        .bind(&body.status)
        .execute(&state.db)
        .await?;

    let payload = json!({
        "test_id": test_id,
        "result_id": result_id,
        "status": body.status,
        "run_id": run_id
    });
    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "result.created".into(),
        payload: payload.clone(),
    });
    spawn_deliver_event(state.clone(), project_id, "result.created", payload);
    spawn_deliver_event(
        state.clone(),
        project_id,
        "run.updated",
        json!({ "run_id": run_id }),
    );

    let record = load_result(&state, result_id).await?;
    Ok((StatusCode::CREATED, Json(record)))
}

#[derive(Debug, sqlx::FromRow)]
struct ResultRow {
    id: Uuid,
    test_id: Uuid,
    status: String,
    comment: String,
    elapsed_ms: Option<i32>,
    reporter_id: Option<Uuid>,
    created_at: chrono::DateTime<Utc>,
    error_signature: Option<String>,
    env: Option<String>,
    commit_sha: Option<String>,
    branch: Option<String>,
    attempt: Option<i32>,
    raw_failure: Option<serde_json::Value>,
}

impl ResultRow {
    fn into_record(self) -> AppResult<ResultRecord> {
        let raw_failure = match self.raw_failure {
            Some(value) if !value.is_null() => Some(
                serde_json::from_value(value)
                    .map_err(|e| AppError::Anyhow(anyhow::anyhow!("stored raw_failure: {e}")))?,
            ),
            _ => None,
        };
        Ok(ResultRecord {
            id: self.id,
            test_id: self.test_id,
            status: self.status,
            comment: self.comment,
            elapsed_ms: self.elapsed_ms,
            reporter_id: self.reporter_id,
            created_at: self.created_at,
            error_signature: self.error_signature,
            env: self.env,
            commit_sha: self.commit_sha,
            branch: self.branch,
            attempt: self.attempt,
            raw_failure,
        })
    }
}

pub(crate) async fn load_result(state: &AppState, id: Uuid) -> AppResult<ResultRecord> {
    let row: Option<ResultRow> = sqlx::query_as(
        r#"
        SELECT id, test_id, status, comment, elapsed_ms, reporter_id, created_at,
               error_signature, env, commit_sha, branch, attempt, raw_failure
        FROM results
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    row.ok_or(AppError::NotFound)?.into_record()
}

pub(crate) async fn get_result(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ResultRecord>> {
    user.require("cases.view")?;
    Ok(Json(load_result(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, Clone, utoipa::ToSchema)]
pub struct BulkResultItem {
    pub test_id: Option<Uuid>,
    pub case_external_key: Option<String>,
    pub case_title: Option<String>,
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(default)]
    pub error_signature: Option<String>,
    /// Environment name.
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(default)]
    pub attempt: Option<i32>,
    #[serde(default)]
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct BulkResults {
    #[serde(default)]
    pub dry_run: bool,
    /// Fixed strategy: external_key_then_title
    #[serde(default = "default_match_strategy")]
    pub r#match: String,
    pub results: Vec<BulkResultItem>,
}

fn default_match_strategy() -> String {
    "external_key_then_title".into()
}


async fn resolve_test_id(
    state: &AppState,
    run_id: Uuid,
    item: &BulkResultItem,
) -> AppResult<Option<(Uuid, String)>> {
    if let Some(tid) = item.test_id {
        let key: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.id = $1 AND t.run_id = $2
            "#,
        )
        .bind(tid)
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?;
        return Ok(key.map(|k| (tid, k)));
    }

    if let Some(ref key) = item.case_external_key {
        let found: Option<(Uuid, String)> = sqlx::query_as(
            r#"
            SELECT t.id, c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND c.external_key = $2
            "#,
        )
        .bind(run_id)
        .bind(key)
        .fetch_optional(&state.db)
        .await?;
        if found.is_some() {
            return Ok(found);
        }
    }

    if let Some(ref title) = item.case_title {
        let found: Option<(Uuid, String)> = sqlx::query_as(
            r#"
            SELECT t.id, c.external_key FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND lower(c.title) = lower($2)
            "#,
        )
        .bind(run_id)
        .bind(title)
        .fetch_optional(&state.db)
        .await?;
        return Ok(found);
    }

    Ok(None)
}

async fn bulk_ingest_results(
    State(state): State<AppState>,
    user: AuthUser,
    Path(run_id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<BulkResults>,
) -> AppResult<Json<Value>> {
    user.require("results.edit")?;

    let body_hash = {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(&body).unwrap_or_default());
        hex::encode(hasher.finalize())
    };
    let route = format!("POST /runs/{run_id}/results/bulk");
    let idem_key = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if let Some(ref key) = idem_key {
        let existing: Option<(String, Value, chrono::DateTime<Utc>)> = sqlx::query_as(
            r#"
            SELECT body_hash, response, created_at FROM idempotency_keys
            WHERE key = $1 AND user_id = $2 AND route = $3
            "#,
        )
        .bind(key)
        .bind(user.id)
        .bind(&route)
        .fetch_optional(&state.db)
        .await?;
        if let Some((stored_hash, response, created_at)) = existing {
            if created_at + ChronoDuration::hours(24) < Utc::now() {
                sqlx::query(
                    "DELETE FROM idempotency_keys WHERE key = $1 AND user_id = $2 AND route = $3",
                )
                .bind(key)
                .bind(user.id)
                .bind(&route)
                .execute(&state.db)
                .await?;
            } else if stored_hash != body_hash {
                return Err(AppError::Conflict(
                    "Idempotency-Key reused with different body".into(),
                ));
            } else {
                return Ok(Json(response));
            }
        }
    }

    let mut created = 0usize;
    let mut matched = 0usize;
    let mut unmatched = Vec::new();
    let mut errors = Vec::new();
    let mut created_results = Vec::new();

    for (idx, item) in body.results.iter().enumerate() {
        match resolve_test_id(&state, run_id, item).await {
            Ok(Some((test_id, key))) => {
                matched += 1;
                if body.dry_run {
                    continue;
                }
                match create_result(
                    State(state.clone()),
                    user.clone(),
                    Path(test_id),
                    Json(CreateResult {
                        status: item.status.clone(),
                        comment: item.comment.clone(),
                        elapsed_ms: item.elapsed_ms,
                        error_signature: item.error_signature.clone(),
                        env: item.env.clone(),
                        commit_sha: item.commit_sha.clone(),
                        branch: item.branch.clone(),
                        attempt: item.attempt,
                        raw_failure: item.raw_failure.clone(),
                    }),
                )
                .await
                {
                    Ok((_, Json(record))) => {
                        created += 1;
                        created_results.push(json!({
                            "index": i32::try_from(idx).unwrap_or(i32::MAX),
                            "result_id": record.id,
                            "key": key,
                        }));
                    }
                    Err(e) => errors.push(json!({
                        "index": idx,
                        "key": key,
                        "error": e.to_string()
                    })),
                }
            }
            Ok(None) => {
                unmatched.push(json!({
                    "index": idx,
                    "key": item.case_external_key.clone().or(item.case_title.clone()),
                    "reason": "test not found in run"
                }));
            }
            Err(e) => errors.push(json!({ "index": idx, "error": e.to_string() })),
        }
    }

    let response = json!({
        "created": created,
        "matched": matched,
        "unmatched": unmatched,
        "errors": errors,
        "dry_run": body.dry_run,
        "match": body.r#match,
        "created_results": created_results,
    });

    if let Some(ref key) = idem_key {
        if !body.dry_run {
            let _ = sqlx::query(
                r#"
                INSERT INTO idempotency_keys (key, user_id, route, body_hash, response)
                VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT (key, user_id, route) DO UPDATE
                SET body_hash = EXCLUDED.body_hash,
                    response = EXCLUDED.response,
                    created_at = now()
                "#,
            )
            .bind(key)
            .bind(user.id)
            .bind(&route)
            .bind(&body_hash)
            .bind(&response)
            .execute(&state.db)
            .await;
        }
    }

    Ok(Json(response))
}


#[cfg(test)]
mod cli_payload_tests {
    use super::BulkResultItem;

    #[test]
    fn junit_cli_shape_deserializes_without_test_id() {
        let raw = r#"{
            "case_external_key":"com.example.LoginTest.signs in",
            "case_title":"signs in",
            "status":"failed",
            "comment":"AssertionError: expected true",
            "elapsed_ms":1500,
            "env":"ci",
            "commit_sha":"abc",
            "branch":"main",
            "attempt":1,
            "raw_failure":{
                "type":"AssertionError",
                "message":"expected true",
                "stack":"at Foo.java:1",
                "stdout":"log",
                "stderr":"warn"
            }
        }"#;
        let item: BulkResultItem = serde_json::from_str(raw).expect("cli payload");
        assert!(item.test_id.is_none());
        assert_eq!(item.attempt, Some(1));
        assert_eq!(item.env.as_deref(), Some("ci"));
        let raw = item.raw_failure.expect("raw_failure");
        assert_eq!(raw.failure_type.as_deref(), Some("AssertionError"));
        assert_eq!(raw.stdout.as_deref(), Some("log"));
    }
}

