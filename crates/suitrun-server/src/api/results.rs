use super::prelude::*;
use crate::auth::{CasesEdit, CasesView, ResultsEdit};
use axum::extract::Multipart;
use axum::response::Response;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::storage::{attachment_response, read_stored, remove_stored, safe_filename, store_bytes};
use crate::state::RunEvent;
use crate::webhooks::enqueue_event_best_effort;
use suitrun_api_types::{
    ArtifactKind, BulkIngestResponse, BulkResultItem, BulkResults, CreatedResultRef, RawFailure,
    UnmatchedItem, MAX_ARTIFACT_BYTES,
};

pub(crate) const MAX_ARTIFACT_BODY: usize = MAX_ARTIFACT_BYTES + 256 * 1024;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visual: Option<crate::visual::VisualTriage>,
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
    #[sqlx(json(nullable))]
    visual: Option<crate::visual::VisualTriage>,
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
            visual: self.visual,
        })
    }
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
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

pub(crate) struct EvidenceWrite {
    /// Stored fingerprint (client-supplied when present; else raw-derived for failed).
    error_signature: Option<String>,
    /// Clustering fingerprint from redacted `raw_failure` (independent of client field).
    cluster_signature: Option<String>,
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
    let cluster_signature = redacted
        .as_ref()
        .and_then(crate::triage::signature_from_raw);
    let mut signature = blank_to_none(error_signature);
    if signature.is_none() && status == "failed" {
        signature = cluster_signature.clone();
    }
    let raw_failure = redacted
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| AppError::BadRequest(format!("raw_failure: {e}")))?;
    Ok(EvidenceWrite {
        error_signature: signature,
        cluster_signature,
        env: blank_to_none(env),
        commit_sha: blank_to_none(commit_sha),
        branch: blank_to_none(branch),
        attempt,
        raw_failure,
    })
}

#[derive(Debug, sqlx::FromRow)]
struct TestRunCaseProject {
    run_id: Uuid,
    case_id: Uuid,
    project_id: Uuid,
}

#[utoipa::path(post, path = "/api/v1/tests/{id}/results", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Test id")), request_body = CreateResult,
    responses( (status = 201, description = "Result recorded", body = ResultRecord), (status = 400, description = "Invalid evidence", body = crate::error::ErrorBody) ))]
pub(crate) async fn create_result(
    State(state): State<AppState>,
    user: ResultsEdit,
    Path(test_id): Path<Uuid>,
    Json(body): Json<CreateResult>,
) -> AppResult<(StatusCode, Json<ResultRecord>)> {
    let evidence = evidence_write(
        body.error_signature.clone(),
        body.env.clone(),
        body.commit_sha.clone(),
        body.branch.clone(),
        body.attempt,
        body.raw_failure.as_ref(),
        &body.status,
    )?;
    let row: Option<TestRunCaseProject> = sqlx::query_as(
        "SELECT t.run_id, t.case_id, r.project_id FROM tests t JOIN runs r ON r.id = t.run_id WHERE t.id = $1",
    )
    .bind(test_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(TestRunCaseProject {
        run_id,
        case_id,
        project_id,
    }) = row
    else {
        return Err(AppError::NotFound);
    };

    let status = crate::quarantine::effective_status(
        &state.db,
        project_id,
        case_id,
        &body.status,
        evidence.cluster_signature.as_deref(),
    )
    .await?;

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
    .bind(&status)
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
        .bind(&status)
        .execute(&state.db)
        .await?;

    if status == "passed" {
        crate::quarantine::note_pass(&state.db, project_id, case_id, user.id).await?;
    }

    let payload = json!({
        "test_id": test_id,
        "result_id": result_id,
        "status": status,
        "run_id": run_id
    });
    let _ = state.run_events.send(RunEvent {
        run_id,
        kind: "result.created".into(),
        payload: payload.clone(),
    });
    enqueue_event_best_effort(&state.db, project_id, "result.created", payload).await;
    enqueue_event_best_effort(
        &state.db,
        project_id,
        "run.updated",
        json!({ "run_id": run_id }),
    )
    .await;

    let record = load_result(&state, result_id).await?;
    Ok((StatusCode::CREATED, Json(record)))
}

pub(crate) async fn load_result(state: &AppState, id: Uuid) -> AppResult<ResultRecord> {
    let row: Option<ResultRow> = sqlx::query_as(&format!(
        r#"
        SELECT r.id, r.test_id, r.status, r.comment, r.elapsed_ms, r.reporter_id, r.created_at,
               r.error_signature, r.env, r.commit_sha, r.branch, r.attempt, r.raw_failure,
               {visual} AS visual
        FROM results r
        LEFT JOIN result_visual_triage v ON v.result_id = r.id
        WHERE r.id = $1
        "#,
        visual = crate::visual::VISUAL_JSON_SELECT,
    ))
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    row.ok_or(AppError::NotFound)?.into_record()
}

#[utoipa::path(get, path = "/api/v1/results/{id}", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Result id")),
    responses( (status = 200, description = "Result", body = ResultRecord), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn get_result(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ResultRecord>> {
    Ok(Json(load_result(&state, id).await?))
}

#[derive(Debug, sqlx::FromRow)]
struct IdKey {
    id: Uuid,
    external_key: String,
}

#[derive(Debug, sqlx::FromRow)]
struct IdempotencyRow {
    body_hash: String,
    response: Value,
    created_at: DateTime<Utc>,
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
        let found: Option<IdKey> = sqlx::query_as(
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
        if let Some(IdKey { id, external_key }) = found {
            return Ok(Some((id, external_key)));
        }
    }

    if let Some(ref title) = item.case_title {
        let found: Option<IdKey> = sqlx::query_as(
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
        return Ok(found.map(|r| (r.id, r.external_key)));
    }

    Ok(None)
}

/// Shared bulk ingest used by REST and MCP `report_results`.
pub async fn ingest_bulk(
    state: &AppState,
    user: &crate::auth::AuthUser,
    run_id: Uuid,
    body: BulkResults,
    idem_key: Option<&str>,
) -> AppResult<BulkIngestResponse> {
    let body_hash = {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(&body).unwrap_or_default());
        hex::encode(hasher.finalize())
    };
    let route = format!("POST /runs/{run_id}/results/bulk");

    if let Some(key) = idem_key {
        let existing: Option<IdempotencyRow> = sqlx::query_as(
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
        if let Some(IdempotencyRow {
            body_hash: stored_hash,
            response,
            created_at,
        }) = existing
        {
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
                return serde_json::from_value(response)
                    .map_err(|e| AppError::Anyhow(anyhow::anyhow!("idempotency response: {e}")));
            }
        }
    }

    let reporter = ResultsEdit(user.clone());
    let mut created = 0usize;
    let mut matched = 0usize;
    let mut unmatched = Vec::new();
    let mut errors = Vec::new();
    let mut created_results = Vec::new();

    for (idx, item) in body.results.iter().enumerate() {
        match resolve_test_id(state, run_id, item).await {
            Ok(Some((test_id, key))) => {
                matched += 1;
                if body.dry_run {
                    continue;
                }
                match create_result(
                    State(state.clone()),
                    reporter.clone(),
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
                        created_results.push(CreatedResultRef {
                            index: i32::try_from(idx).unwrap_or(i32::MAX),
                            result_id: record.id,
                            key,
                        });
                    }
                    Err(e) => errors.push(json!({
                        "index": idx,
                        "key": key,
                        "error": e.to_string()
                    })),
                }
            }
            Ok(None) => {
                unmatched.push(UnmatchedItem {
                    index: i32::try_from(idx).unwrap_or(i32::MAX),
                    key: item.case_external_key.clone().or(item.case_title.clone()),
                    reason: "test not found in run".into(),
                });
            }
            Err(e) => errors.push(json!({ "index": idx, "error": e.to_string() })),
        }
    }

    let (quarantine_policy_enabled, blocking_failures) = if body.dry_run {
        (false, 0)
    } else {
        let policy: Option<bool> = sqlx::query_scalar(
            r#"
            SELECT p.quarantine_policy_enabled
            FROM runs r
            JOIN projects p ON p.id = r.project_id
            WHERE r.id = $1
            "#,
        )
        .bind(run_id)
        .fetch_optional(&state.db)
        .await?;
        let Some(policy) = policy else {
            return Err(AppError::NotFound);
        };
        let blocking = if policy {
            i32::try_from(crate::quarantine::blocking_failure_count(&state.db, run_id).await?)
                .unwrap_or(i32::MAX)
        } else {
            0
        };
        (policy, blocking)
    };

    let response = BulkIngestResponse {
        created: i32::try_from(created).unwrap_or(i32::MAX),
        matched: i32::try_from(matched).unwrap_or(i32::MAX),
        unmatched,
        errors,
        dry_run: body.dry_run,
        r#match: body.r#match.clone(),
        created_results,
        quarantine_policy_enabled,
        blocking_failures,
    };

    if let Some(key) = idem_key {
        if !body.dry_run {
            let response_value = serde_json::to_value(&response)
                .map_err(|e| AppError::Anyhow(anyhow::anyhow!("idempotency encode: {e}")))?;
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
            .bind(&response_value)
            .execute(&state.db)
            .await;
        }
    }

    Ok(response)
}

#[utoipa::path(post, path = "/api/v1/runs/{id}/results/bulk", tag = "runs", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Run id")), request_body = BulkResults,
    responses( (status = 200, description = "Bulk ingest summary", body = BulkIngestResponse), (status = 409, description = "Idempotency conflict", body = crate::error::ErrorBody) ))]
pub(crate) async fn bulk_ingest_results(
    State(state): State<AppState>,
    user: ResultsEdit,
    Path(run_id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<BulkResults>,
) -> AppResult<Json<BulkIngestResponse>> {
    let idem_key = headers.get("Idempotency-Key").and_then(|v| v.to_str().ok());
    Ok(Json(
        ingest_bulk(&state, &user, run_id, body, idem_key).await?,
    ))
}

pub(crate) fn parse_artifact_kind(raw: &str) -> AppResult<&'static str> {
    ArtifactKind::parse(raw)
        .map(ArtifactKind::as_str)
        .map_err(|err| AppError::BadRequest(err.to_string()))
}

pub(crate) async fn result_project_id<'c, E>(executor: E, result_id: Uuid) -> AppResult<Uuid>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    let project_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT r.project_id
        FROM results res
        JOIN tests t ON t.id = res.test_id
        JOIN runs r ON r.id = t.run_id
        WHERE res.id = $1
        "#,
    )
    .bind(result_id)
    .fetch_optional(executor)
    .await?;
    project_id.ok_or(AppError::NotFound)
}

#[derive(Debug, sqlx::FromRow)]
struct StoredFile {
    filename: String,
    content_type: String,
    storage_key: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct AttachmentCreated {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub byte_size: i64,
    pub sha256: String,
}

#[utoipa::path(post, path = "/api/v1/results/{id}/artifacts", tag = "artifacts", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Result id")),
    responses( (status = 201, description = "Uploaded. Multipart fields: kind (screenshot | trace | video | log | other | baseline | actual) and file. Maximum file size is 64 MiB.", body = ResultArtifactRecord), (status = 400, description = "Invalid kind or empty file", body = crate::error::ErrorBody), (status = 404, description = "Result not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn upload_result_artifact(
    State(state): State<AppState>,
    user: ResultsEdit,
    Path(result_id): Path<Uuid>,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<ResultArtifactRecord>)> {
    let project_id = result_project_id(&state.db, result_id).await?;

    let mut kind_raw: Option<String> = None;
    let mut filename = String::from("upload.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "kind" => {
                kind_raw = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| AppError::BadRequest(e.to_string()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = safe_filename(fname);
                }
                if let Some(ct) = field.content_type() {
                    content_type = ct.to_string();
                }
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?
                    .to_vec();
            }
            _ => {}
        }
    }

    let kind = parse_artifact_kind(kind_raw.as_deref().unwrap_or(""))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }
    if data.len() > MAX_ARTIFACT_BYTES {
        return Err(AppError::BadRequest(format!(
            "artifact exceeds {} MiB limit",
            MAX_ARTIFACT_BYTES / (1024 * 1024)
        )));
    }

    let stored = store_bytes(
        &state.config.attachment_dir,
        format!("{project_id}/results/{result_id}/{}", Uuid::new_v4()),
        &data,
    )
    .await?;

    let row = sqlx::query_as::<_, ResultArtifactRecord>(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key, uploaded_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
        "#,
    )
    .bind(result_id)
    .bind(project_id)
    .bind(kind)
    .bind(&filename)
    .bind(&content_type)
    .bind(stored.byte_size)
    .bind(&stored.sha256)
    .bind(&stored.storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    if matches!(kind, "baseline" | "actual") {
        crate::jobs::enqueue_visual_triage_if_ready(&state.db, result_id).await?;
    }

    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct OverrideVisual {
    pub verdict: crate::visual::VisualVerdict,
    #[serde(default)]
    pub rationale: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct OverrideVisualResponse {
    pub result_id: Uuid,
    pub verdict: crate::visual::VisualVerdict,
}

#[utoipa::path(post, path = "/api/v1/results/{id}/visual/override", tag = "ai", security(("bearer" = [])),
    params(("id" = Uuid, Path)), request_body = OverrideVisual,
    responses((status = 200, description = "Override stored", body = OverrideVisualResponse)))]
pub(crate) async fn override_visual(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<OverrideVisual>,
) -> AppResult<Json<OverrideVisualResponse>> {
    crate::visual::override_verdict(&state.db, id, user.id, body.verdict, &body.rationale).await?;
    Ok(Json(OverrideVisualResponse {
        result_id: id,
        verdict: body.verdict,
    }))
}

#[utoipa::path(get, path = "/api/v1/results/{id}/artifacts", tag = "artifacts", security(("bearer" = [])), params(("id" = Uuid, Path, description = "Result id"), ListQuery),
    responses( (status = 200, description = "Artifacts for the result", body = Page<ResultArtifactRecord>), (status = 404, description = "Result not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn list_result_artifacts(
    State(state): State<AppState>,
    _user: CasesView,
    Path(result_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<ResultArtifactRecord>>> {
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM results WHERE id = $1")
        .bind(result_id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"
            SELECT id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
            FROM result_artifacts
            WHERE result_id = $1
            ORDER BY created_at, id
            LIMIT $2 OFFSET $3
            "#,
            "SELECT count(*) FROM result_artifacts WHERE result_id = $1",
            result_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/results/{id}/artifacts/{artifact_id}", tag = "artifacts", security(("bearer" = [])), params( ("id" = Uuid, Path, description = "Result id"), ("artifact_id" = Uuid, Path, description = "Artifact id") ),
    responses( (status = 200, description = "Artifact bytes"), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn download_result_artifact(
    State(state): State<AppState>,
    _user: CasesView,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Response> {
    let row: Option<StoredFile> = sqlx::query_as(
        r#"
        SELECT filename, content_type, storage_key
        FROM result_artifacts
        WHERE id = $1 AND result_id = $2
        "#,
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(StoredFile {
        filename,
        content_type,
        storage_key,
    }) = row
    else {
        return Err(AppError::NotFound);
    };
    let data = read_stored(&state.config.attachment_dir, &storage_key).await?;
    Ok(attachment_response(&filename, content_type, data))
}

#[utoipa::path(delete, path = "/api/v1/results/{id}/artifacts/{artifact_id}", tag = "artifacts", security(("bearer" = [])), params( ("id" = Uuid, Path, description = "Result id"), ("artifact_id" = Uuid, Path, description = "Artifact id") ),
    responses( (status = 204, description = "Deleted"), (status = 404, description = "Not found", body = crate::error::ErrorBody) ))]
pub(crate) async fn delete_result_artifact(
    State(state): State<AppState>,
    _user: ResultsEdit,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    let storage_key: Option<String> = sqlx::query_scalar(
        "SELECT storage_key FROM result_artifacts WHERE id = $1 AND result_id = $2",
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM result_artifacts WHERE id = $1 AND result_id = $2")
        .bind(artifact_id)
        .bind(result_id)
        .execute(&state.db)
        .await?;
    remove_stored(&state, &storage_key).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/v1/attachments", tag = "attachments", security(("bearer" = [])),
    responses((status = 201, description = "Uploaded — multipart owner_type, owner_id, project_id, file", body = AttachmentCreated)))]
pub(crate) async fn upload_attachment(
    State(state): State<AppState>,
    user: CasesEdit,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<AttachmentCreated>)> {
    let mut owner_type = String::from("case");
    let mut owner_id: Option<Uuid> = None;
    let mut project_id: Option<Uuid> = None;
    let mut filename = String::from("upload.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "owner_type" => {
                owner_type = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
            }
            "owner_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                owner_id = Some(
                    Uuid::parse_str(&t).map_err(|_| AppError::BadRequest("bad owner_id".into()))?,
                );
            }
            "project_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                project_id = Some(
                    Uuid::parse_str(&t)
                        .map_err(|_| AppError::BadRequest("bad project_id".into()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = safe_filename(fname);
                }
                if let Some(ct) = field.content_type() {
                    content_type = ct.to_string();
                }
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?
                    .to_vec();
            }
            _ => {}
        }
    }

    let owner_id = owner_id.ok_or_else(|| AppError::BadRequest("owner_id required".into()))?;
    let project_id =
        project_id.ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }

    let stored = store_bytes(
        &state.config.attachment_dir,
        format!("{project_id}/{}", Uuid::new_v4()),
        &data,
    )
    .await?;

    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO attachments (owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key, uploaded_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
    )
    .bind(&owner_type)
    .bind(owner_id)
    .bind(project_id)
    .bind(&filename)
    .bind(&content_type)
    .bind(stored.byte_size)
    .bind(&stored.sha256)
    .bind(&stored.storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(AttachmentCreated {
            id,
            filename,
            content_type,
            byte_size: stored.byte_size,
            sha256: stored.sha256,
        }),
    ))
}

#[utoipa::path(get, path = "/api/v1/attachments/{id}", tag = "attachments", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Attachment bytes")))]
pub(crate) async fn download_attachment(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Response> {
    let row: Option<StoredFile> = sqlx::query_as(
        r#"SELECT filename, content_type, storage_key FROM attachments WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(StoredFile {
        filename,
        content_type,
        storage_key,
    }) = row
    else {
        return Err(AppError::NotFound);
    };
    let data = read_stored(&state.config.attachment_dir, &storage_key).await?;
    Ok(attachment_response(&filename, content_type, data))
}

#[utoipa::path(delete, path = "/api/v1/attachments/{id}", tag = "attachments", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_attachment(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let storage_key: Option<String> =
        sqlx::query_scalar("SELECT storage_key FROM attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    remove_stored(&state, &storage_key).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod cli_payload_tests {
    use suitrun_api_types::BulkResultItem;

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
