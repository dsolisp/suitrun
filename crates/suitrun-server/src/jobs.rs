//! Job queue: transactional claim, match-dispatch handlers, retry, enqueue.
//!
//! Claim commits `pending` → `running` before a handler runs, so a slow handler
//! does not hold the row lock. `FOR UPDATE SKIP LOCKED` stays inside that
//! transaction (issue #15).
//!
//! Retryable handler errors go back to `pending` with `run_at` set in the
//! future and `last_error` stored. After [`MAX_ATTEMPTS`] the row is `failed`
//! and is not claimed again. Unknown kinds and invalid payloads fail
//! immediately.
//!
//! Closing a run enqueues one `triage` job. A partial unique index on
//! `(kind, dedupe_key)` keeps a second close from inserting another row while
//! the first is `pending` or `running`. Webhook deliveries use
//! [`KIND_WEBHOOK_DELIVERY`] (issue #33).

use std::future::Future;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::state::AppState;

/// Running jobs older than this are returned to `pending` so a crashed worker
/// does not leave them locked. A row that already used [`MAX_ATTEMPTS`] is
/// marked `failed` instead.
pub const STALE_LOCK: Duration = Duration::from_secs(15 * 60);

/// Claims that may run for one job. The claim increments `attempts` before the
/// handler runs, so the fifth failure is terminal.
pub const MAX_ATTEMPTS: i32 = 5;

/// Payload is `{ "run_id": "<uuid>" }`.
pub const KIND_TRIAGE: &str = "triage";

/// Payload is `{ "result_id": "<uuid>" }`.
pub const KIND_VISUAL_TRIAGE: &str = "visual_triage";

/// Payload is `{ webhook_id, delivery_id, event, body }`.
pub const KIND_WEBHOOK_DELIVERY: &str = "webhook_delivery";

/// Payload is `{ "case_id": "<uuid>" }`. Refreshes `cases.embedding` when AI is on.
pub const KIND_CASE_EMBED: &str = "case_embed";

/// Payload is `{ "project_id": "<uuid>" }`. Backfills missing case embeddings.
pub const KIND_CASE_EMBED_BACKFILL: &str = "case_embed_backfill";

/// Audit action written when triage finishes clustering a run.
pub const TRIAGE_CLUSTERED_ACTION: &str = "triage.clustered";

const LAST_ERROR_MAX: usize = 2000;

#[cfg(test)]
const KIND_TEST_ALWAYS_RETRY: &str = "test_always_retry";
#[cfg(test)]
const KIND_TEST_RETRY_THEN_OK: &str = "test_retry_then_ok";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

/// HTTP + AI settings shared by every handler.
#[derive(Debug, Clone)]
pub struct WorkerClients {
    pub http: reqwest::Client,
    pub ai: AiConfig,
    pub attachment_dir: PathBuf,
    pub public_url: Option<String>,
    /// Cases scanned per `case_embed_backfill` job (production: [`CASE_BACKFILL_BATCH`]).
    pub case_backfill_batch: i64,
}

impl WorkerClients {
    pub fn from_state(state: &AppState) -> Self {
        Self {
            http: state.http.clone(),
            ai: state.config.ai.clone(),
            attachment_dir: state.config.attachment_dir.clone(),
            public_url: state.config.public_url.clone(),
            case_backfill_batch: crate::embeddings::CASE_BACKFILL_BATCH,
        }
    }

    #[cfg(test)]
    pub fn for_tests(http: reqwest::Client, attachment_dir: PathBuf) -> Self {
        Self {
            http,
            ai: AiConfig::default(),
            attachment_dir,
            public_url: Some("http://suitrun.test".into()),
            case_backfill_batch: crate::embeddings::CASE_BACKFILL_BATCH,
        }
    }
}

#[derive(Debug, Clone)]
pub struct JobContext {
    pub pool: PgPool,
    pub clients: WorkerClients,
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

impl JobContext {
    fn from_claimed(pool: &PgPool, clients: &WorkerClients, job: &ClaimedJob) -> Self {
        Self {
            pool: pool.clone(),
            clients: clients.clone(),
            id: job.id,
            kind: job.kind.clone(),
            payload: job.payload.clone(),
            attempts: job.attempts,
        }
    }
}

/// Claim and run due jobs (integration tests). Pass clients from `from_state` / `for_tests`.
#[cfg(test)]
pub async fn run_once_for_tests(pool: &PgPool, clients: &WorkerClients) -> usize {
    run_once(pool, clients, 10).await.unwrap()
}

/// Why a handler did not finish the job.
#[derive(Debug, Clone)]
pub enum JobError {
    /// Bad payload or a missing entity. The worker does not retry these.
    Permanent(String),
    /// Transient failure. Reschedule until [`MAX_ATTEMPTS`].
    Retryable(String),
}

impl JobError {
    pub fn permanent(message: impl Into<String>) -> Self {
        Self::Permanent(message.into())
    }

    pub fn retry(message: impl Into<String>) -> Self {
        Self::Retryable(message.into())
    }
}

/// Successful handler result. Continuations are typed — no payload mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Done,
    /// Full backfill batch scanned; [`settle_job`] enqueues another pass.
    BackfillMore(Uuid),
}

#[derive(Debug, Deserialize)]
struct TriagePayload {
    run_id: Uuid,
}

/// Delay before the next claim after a retryable failure at this attempt count.
/// Attempt 1 waits 2s, then 4s, 8s, 16s. The shift is capped so a bug in the
/// attempt counter cannot schedule a multi-year wait.
pub fn retry_backoff(attempts: i32) -> Duration {
    let exp = u32::try_from(attempts.saturating_sub(1))
        .unwrap_or(0)
        .min(10);
    Duration::from_secs(2_u64 << exp)
}

/// Queue transition derived from a handler result. Shared by settle, finish, and
/// webhook audit so retry-vs-terminal is decided once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTransition {
    /// `done`, `failed`, or `pending` (retry).
    pub status: &'static str,
    pub error: Option<String>,
    pub retry_delay: Option<Duration>,
}

pub fn job_transition<T>(result: &Result<T, JobError>, attempts: i32) -> JobTransition {
    match result {
        Ok(_) => JobTransition {
            status: "done",
            error: None,
            retry_delay: None,
        },
        Err(JobError::Permanent(error)) => JobTransition {
            status: "failed",
            error: Some(error.clone()),
            retry_delay: None,
        },
        Err(JobError::Retryable(error)) if attempts >= MAX_ATTEMPTS => JobTransition {
            status: "failed",
            error: Some(format!("{error} (stopped after {attempts} attempts)")),
            retry_delay: None,
        },
        Err(JobError::Retryable(error)) => JobTransition {
            status: "pending",
            error: Some(error.clone()),
            retry_delay: Some(retry_backoff(attempts)),
        },
    }
}

async fn dispatch(ctx: JobContext) -> Result<JobOutcome, JobError> {
    match ctx.kind.as_str() {
        KIND_TRIAGE => {
            triage_handler(ctx).await?;
            Ok(JobOutcome::Done)
        }
        KIND_VISUAL_TRIAGE => {
            visual_triage_handler(ctx).await?;
            Ok(JobOutcome::Done)
        }
        KIND_WEBHOOK_DELIVERY => {
            crate::webhooks::deliver_job(ctx).await?;
            Ok(JobOutcome::Done)
        }
        KIND_CASE_EMBED => {
            case_embed_handler(ctx).await?;
            Ok(JobOutcome::Done)
        }
        KIND_CASE_EMBED_BACKFILL => case_embed_backfill_handler(ctx).await,
        #[cfg(test)]
        KIND_TEST_ALWAYS_RETRY => Err(JobError::retry("database unavailable")),
        #[cfg(test)]
        KIND_TEST_RETRY_THEN_OK => {
            if ctx.attempts < 3 {
                Err(JobError::retry(format!("transient {}", ctx.attempts)))
            } else {
                Ok(JobOutcome::Done)
            }
        }
        other => Err(JobError::permanent(format!("unknown job kind '{other}'"))),
    }
}

async fn enqueue_deduped<'c, E>(
    executor: E,
    kind: &str,
    payload: Value,
    dedupe_key: String,
) -> Result<Option<Uuid>, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    sqlx::query_scalar(
        r#"
        INSERT INTO job_queue (kind, payload, dedupe_key)
        VALUES ($1, $2, $3)
        ON CONFLICT DO NOTHING
        RETURNING id
        "#,
    )
    .bind(kind)
    .bind(&payload)
    .bind(dedupe_key)
    .fetch_optional(executor)
    .await
}

/// Insert a `triage` job for `run_id` unless one is already `pending` or `running`.
pub async fn enqueue_triage<'c, E>(executor: E, run_id: Uuid) -> Result<Option<Uuid>, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    enqueue_deduped(
        executor,
        KIND_TRIAGE,
        json!({ "run_id": run_id }),
        run_id.to_string(),
    )
    .await
}

/// Enqueue `visual_triage` when both baseline and actual artifacts exist.
pub async fn enqueue_visual_triage_if_ready(
    pool: &PgPool,
    result_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    let ready: bool = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT kind) = 2 FROM result_artifacts \
         WHERE result_id = $1 AND kind IN ('baseline', 'actual')",
    )
    .bind(result_id)
    .fetch_one(pool)
    .await?;
    if !ready {
        return Ok(None);
    }
    enqueue_deduped(
        pool,
        KIND_VISUAL_TRIAGE,
        json!({ "result_id": result_id }),
        result_id.to_string(),
    )
    .await
}

/// Enqueue a case embedding refresh when AI is enabled. No-op when AI is off.
///
/// Fixed dedupe keys (`case_embed:{id}` / `case_embed:{id}:refresh`) hit the
/// active unique index via `ON CONFLICT` — no `LIKE` scans. A single transaction
/// locks any active base row (`FOR UPDATE`) so a job cannot finish between the
/// conflict check and the refresh decision (no lost edit).
pub async fn enqueue_case_embed(
    pool: &PgPool,
    ai: &crate::config::AiConfig,
    case_id: Uuid,
) -> Result<(), sqlx::Error> {
    if !ai.enabled {
        return Ok(());
    }
    // Content changed → allow a fresh embed attempt after a prior failure.
    sqlx::query("UPDATE cases SET embedding_failed_at = NULL WHERE id = $1")
        .bind(case_id)
        .execute(pool)
        .await?;

    let base = format!("case_embed:{case_id}");
    let payload = json!({ "case_id": case_id });
    let mut tx = pool.begin().await?;
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM job_queue \
         WHERE kind = $1 AND dedupe_key = $2 AND status IN ('pending', 'running') \
         FOR UPDATE",
    )
    .bind(KIND_CASE_EMBED)
    .bind(&base)
    .fetch_optional(&mut *tx)
    .await?;

    match status.as_deref() {
        None => {
            // No active base job (or it finished before we locked). Insert base.
            sqlx::query(
                r#"
                INSERT INTO job_queue (kind, payload, dedupe_key)
                VALUES ($1, $2, $3)
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(KIND_CASE_EMBED)
            .bind(&payload)
            .bind(&base)
            .execute(&mut *tx)
            .await?;
        }
        Some("pending") => {
            // Collapse concurrent edits onto the pending job.
        }
        Some("running") => {
            // Mid-flight embed: queue a refresh under a second fixed key.
            sqlx::query(
                r#"
                INSERT INTO job_queue (kind, payload, dedupe_key)
                VALUES ($1, $2, $3)
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(KIND_CASE_EMBED)
            .bind(&payload)
            .bind(format!("case_embed:{case_id}:refresh"))
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    tx.commit().await?;
    Ok(())
}

/// Enqueue a project-scoped backfill of missing case embeddings when AI is on.
///
/// Single fixed dedupe key `case_embed_backfill:{project}` — `ON CONFLICT` skips
/// while a pending/running chain is already active. Continuations are enqueued
/// after the current job settles to `done` (see [`settle_job`]).
pub async fn enqueue_case_embed_backfill(
    pool: &PgPool,
    ai: &crate::config::AiConfig,
    project_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    if !ai.enabled {
        return Ok(None);
    }
    enqueue_deduped(
        pool,
        KIND_CASE_EMBED_BACKFILL,
        json!({ "project_id": project_id }),
        format!("case_embed_backfill:{project_id}"),
    )
    .await
}

async fn case_embed_handler(ctx: JobContext) -> Result<(), JobError> {
    #[derive(Deserialize)]
    struct Payload {
        case_id: Uuid,
    }
    let payload: Payload = serde_json::from_value(ctx.payload.clone())
        .map_err(|e| JobError::permanent(format!("case_embed payload: {e}")))?;
    crate::embeddings::embed_case(
        &ctx.pool,
        &ctx.clients.http,
        &ctx.clients.ai,
        payload.case_id,
    )
    .await;
    Ok(())
}

async fn case_embed_backfill_handler(ctx: JobContext) -> Result<JobOutcome, JobError> {
    #[derive(Deserialize)]
    struct Payload {
        project_id: Uuid,
    }
    let payload: Payload = serde_json::from_value(ctx.payload.clone())
        .map_err(|e| JobError::permanent(format!("case_embed_backfill payload: {e}")))?;
    let limit = ctx.clients.case_backfill_batch;
    let batch = crate::embeddings::embed_cases_backfill(
        &ctx.pool,
        &ctx.clients.http,
        &ctx.clients.ai,
        payload.project_id,
        limit,
    )
    .await;
    // Fixed dedupe key is still held while `running`; settle enqueues after `done`.
    if batch.scanned as i64 >= limit {
        Ok(JobOutcome::BackfillMore(payload.project_id))
    } else {
        Ok(JobOutcome::Done)
    }
}

/// Insert a `webhook_delivery` job. Each delivery row gets its own job.
pub async fn enqueue_webhook_delivery<'c, E>(
    executor: E,
    webhook_id: Uuid,
    delivery_id: Uuid,
    event: &str,
    body: &Value,
) -> Result<Uuid, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    let payload = json!({
        "webhook_id": webhook_id,
        "delivery_id": delivery_id,
        "event": event,
        "body": body,
    });
    sqlx::query_scalar(
        r#"
        INSERT INTO job_queue (kind, payload)
        VALUES ($1, $2)
        RETURNING id
        "#,
    )
    .bind(KIND_WEBHOOK_DELIVERY)
    .bind(&payload)
    .fetch_one(executor)
    .await
}

/// Reclaim stale locks, claim due jobs, and run their handlers.
/// Returns how many jobs were claimed on this pass.
pub async fn run_once(
    pool: &PgPool,
    clients: &WorkerClients,
    limit: i64,
) -> Result<usize, sqlx::Error> {
    let reclaimed = reclaim_stale_jobs(pool, STALE_LOCK).await?;
    if reclaimed > 0 {
        tracing::warn!(reclaimed, "settled stale running jobs");
    }

    let claimed = claim_pending_jobs(pool, limit).await?;
    let count = claimed.len();
    for job in claimed {
        if let Err(error) = settle_job(pool, clients, job).await {
            tracing::error!(error = %error, "failed to record job outcome");
        }
    }
    Ok(count)
}

async fn settle_job(
    pool: &PgPool,
    clients: &WorkerClients,
    job: ClaimedJob,
) -> Result<(), sqlx::Error> {
    let started = Instant::now();
    let run_id = job
        .payload
        .get("run_id")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let result = dispatch(JobContext::from_claimed(pool, clients, &job)).await;
    let transition = job_transition(&result, job.attempts);
    let continue_project = match &result {
        Ok(JobOutcome::BackfillMore(project_id)) if transition.status == "done" => {
            Some(*project_id)
        }
        _ => None,
    };
    let updated = finish_claimed_job(pool, job.id, &transition).await?;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if updated {
        tracing::info!(
            job_id = %job.id,
            kind = %job.kind,
            attempts = job.attempts,
            run_id,
            duration_ms,
            outcome = transition.status,
            error = transition.error.as_deref().unwrap_or(""),
            "job finished"
        );
    } else {
        tracing::error!(
            job_id = %job.id,
            kind = %job.kind,
            attempts = job.attempts,
            run_id,
            duration_ms,
            "job was no longer running when recording the outcome"
        );
    }
    if let Some(project_id) = continue_project {
        if let Err(e) = enqueue_case_embed_backfill(pool, &clients.ai, project_id).await {
            tracing::warn!(
                %project_id,
                error = %e,
                "enqueue case_embed_backfill continuation failed"
            );
        }
    }
    Ok(())
}

/// Validate `{ "run_id" }`, cluster failures, then optionally label clusters.
/// Clustering errors are retryable. Model failures never fail the job.
async fn triage_handler(ctx: JobContext) -> Result<(), JobError> {
    let TriagePayload { run_id } = serde_json::from_value(ctx.payload)
        .map_err(|e| JobError::permanent(format!("triage payload: {e}")))?;
    crate::triage::triage_run(&ctx.pool, run_id).await?;
    // Emit after clustering so the payload can include cluster counts. AI side
    // effects below must not gate or duplicate this event.
    // Best-effort: clustering already committed; a failed enqueue must not undo
    // triage. Delivery is at-least-once only when enqueue succeeds — see docs/webhooks.md.
    if let Err(e) =
        crate::webhooks::enqueue_run_triaged(&ctx.pool, ctx.clients.public_url.as_deref(), run_id)
            .await
    {
        tracing::error!(error = %e, %run_id, "failed to enqueue run.triaged webhook");
    }
    // Embeddings + labels are optional AI side effects; never fail the triage job.
    crate::embeddings::embed_run(&ctx.pool, &ctx.clients.http, &ctx.clients.ai, run_id).await;
    crate::labeling::label_run(&ctx.pool, &ctx.clients.http, &ctx.clients.ai, run_id).await;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct VisualTriagePayload {
    result_id: Uuid,
}

async fn visual_triage_handler(ctx: JobContext) -> Result<(), JobError> {
    let VisualTriagePayload { result_id } = serde_json::from_value(ctx.payload)
        .map_err(|e| JobError::permanent(format!("visual_triage payload: {e}")))?;
    crate::visual::triage_result(
        &ctx.pool,
        &ctx.clients.attachment_dir,
        &ctx.clients.http,
        &ctx.clients.ai,
        result_id,
    )
    .await
    .map_err(|e| match e {
        crate::error::AppError::NotFound | crate::error::AppError::BadRequest(_) => {
            JobError::permanent(e.to_string())
        }
        other => JobError::retry(other.to_string()),
    })
}

/// Claim up to `limit` due jobs. The row lock is held until `running` is committed.
pub async fn claim_pending_jobs(pool: &PgPool, limit: i64) -> Result<Vec<ClaimedJob>, sqlx::Error> {
    claim_pending_jobs_holding(pool, limit, std::future::ready(())).await
}

/// Same as [`claim_pending_jobs`], but polls `hold` while the claim transaction
/// still holds row locks. Tests use this to prove a second worker cannot take
/// the same rows.
pub(crate) async fn claim_pending_jobs_holding<F>(
    pool: &PgPool,
    limit: i64,
    hold: F,
) -> Result<Vec<ClaimedJob>, sqlx::Error>
where
    F: Future<Output = ()> + Send,
{
    if limit <= 0 {
        return Ok(Vec::new());
    }
    let limit = limit.min(100);
    let mut tx = pool.begin().await?;
    // If SKIP LOCKED is dropped, fail the claim instead of waiting on another worker.
    sqlx::query("SET LOCAL lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    let claimed: Vec<ClaimedJob> = sqlx::query_as(
        r#"
        UPDATE job_queue
        SET status = 'running',
            locked_at = now(),
            attempts = attempts + 1
        WHERE id IN (
            SELECT id
            FROM job_queue
            WHERE status = 'pending' AND run_at <= now()
            ORDER BY run_at, id
            LIMIT $1
            FOR UPDATE SKIP LOCKED
        )
        RETURNING id, kind, payload, attempts
        "#,
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    hold.await;
    tx.commit().await?;
    Ok(claimed)
}

/// Record the handler result for a job this process has already claimed.
/// Returns false when the row is no longer `running`.
async fn finish_claimed_job(
    pool: &PgPool,
    id: Uuid,
    transition: &JobTransition,
) -> Result<bool, sqlx::Error> {
    let last_error = transition.error.as_deref().map(clip_error);
    let delay_secs = transition
        .retry_delay
        .map(|d| i32::try_from(d.as_secs()).unwrap_or(i32::MAX));
    let rows = sqlx::query(
        r#"
        UPDATE job_queue
        SET status = $2,
            last_error = $3,
            locked_at = NULL,
            run_at = CASE
                WHEN $4::int IS NULL THEN run_at
                ELSE now() + make_interval(secs => $4)
            END
        WHERE id = $1 AND status = 'running'
        "#,
    )
    .bind(id)
    .bind(transition.status)
    .bind(last_error)
    .bind(delay_secs)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(rows == 1)
}

fn clip_error(error: &str) -> String {
    if error.len() <= LAST_ERROR_MAX {
        return error.to_string();
    }
    let mut end = LAST_ERROR_MAX;
    while !error.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &error[..end])
}

/// Move stale `running` rows back to `pending`, or to `failed` when they have
/// already been claimed [`MAX_ATTEMPTS`] times.
pub async fn reclaim_stale_jobs(pool: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    let secs = i32::try_from(older_than.as_secs()).unwrap_or(i32::MAX);
    let rows = sqlx::query(
        r#"
        UPDATE job_queue
        SET status = CASE WHEN attempts >= $2 THEN 'failed' ELSE 'pending' END,
            run_at = now(),
            locked_at = NULL,
            last_error = CASE
                WHEN attempts >= $2 THEN 'stopped after max attempts while running'
                ELSE 'reclaimed stale running job'
            END
        WHERE status = 'running'
          AND locked_at IS NOT NULL
          AND locked_at < now() - make_interval(secs => $1)
        "#,
    )
    .bind(secs)
    .bind(MAX_ATTEMPTS)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::api;
    use crate::auth;
    use crate::config::Config;
    use crate::state::{self, AppState};

    async fn insert_job(
        pool: &PgPool,
        kind: &str,
        status: &str,
        attempts: i32,
        run_at_sql: &str,
        locked_at_sql: &str,
        payload: &str,
    ) -> Uuid {
        sqlx::query_scalar(&format!(
            r#"
            INSERT INTO job_queue (kind, payload, status, attempts, run_at, locked_at)
            VALUES ($1, $2::jsonb, $3, $4, {run_at_sql}, {locked_at_sql})
            RETURNING id
            "#
        ))
        .bind(kind)
        .bind(payload)
        .bind(status)
        .bind(attempts)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn insert_run(pool: &PgPool, status: &str) -> Uuid {
        let key = format!("k{}", &Uuid::new_v4().simple().to_string()[..12]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'worker') RETURNING id",
        )
        .bind(&key)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO runs (project_id, name, status) VALUES ($1, 'run', $2) RETURNING id",
        )
        .bind(project_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn job_row(pool: &PgPool, id: Uuid) -> (String, i32, Option<String>) {
        sqlx::query_as("SELECT status, attempts, last_error FROM job_queue WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn due_in_secs(pool: &PgPool, id: Uuid) -> f64 {
        sqlx::query_scalar(
            "SELECT EXTRACT(EPOCH FROM (run_at - now()))::float8 FROM job_queue WHERE id = $1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn make_due(pool: &PgPool, id: Uuid) {
        sqlx::query("UPDATE job_queue SET run_at = now() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }

    db_test!(claim_holds_locks_until_status_changes, |pool, _dir| {
        let a = insert_job(&pool, "probe", "pending", 0, "now()", "NULL", "{}").await;
        let b = insert_job(&pool, "probe", "pending", 0, "now()", "NULL", "{}").await;
        let c = insert_job(&pool, "probe", "pending", 0, "now()", "NULL", "{}").await;
        let future = insert_job(
            &pool,
            "probe",
            "pending",
            0,
            "now() + interval '1 day'",
            "NULL",
            "{}",
        )
        .await;

        let other = pool.clone();
        let mut second_ids = Vec::new();
        let first = claim_pending_jobs_holding(&pool, 2, async {
            let second = claim_pending_jobs(&other, 10).await.expect("second claim");
            second_ids = second.into_iter().map(|job| job.id).collect();
        })
        .await
        .expect("first claim");

        let first_ids: Vec<Uuid> = first.iter().map(|job| job.id).collect();
        assert_eq!(first_ids.len(), 2, "first worker should lock two due jobs");
        assert!(
            first_ids.iter().all(|id| *id != future),
            "a future job must stay pending"
        );
        assert!(
            second_ids.iter().all(|id| !first_ids.contains(id)),
            "second worker took a row the first worker still holds: {second_ids:?} vs {first_ids:?}"
        );
        assert_eq!(
            second_ids.len(),
            1,
            "the unlocked due job should be claimed"
        );
        assert!(!second_ids.contains(&future));

        let claimed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE status = 'running' AND locked_at IS NOT NULL AND attempts = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(claimed, 3);

        let again = claim_pending_jobs(&pool, 10).await.unwrap();
        assert!(again.is_empty(), "nothing due should remain");

        let future_status: String =
            sqlx::query_scalar("SELECT status FROM job_queue WHERE id = $1")
                .bind(future)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(future_status, "pending");

        let ids = [a, b, c];
        assert!(ids
            .iter()
            .any(|id| first_ids.contains(id) || second_ids.contains(id)));
    });

    db_test!(unhandled_kind_is_failed_not_done, |pool, dir| {
        let id = insert_job(&pool, "mystery", "pending", 0, "now()", "NULL", "{}").await;
        let pending_finish = finish_claimed_job(&pool, id, &job_transition(&Ok(()), 0))
            .await
            .unwrap();
        assert!(
            !pending_finish,
            "finish must not touch a job this worker did not claim"
        );

        let http = state::http_client();
        let clients = WorkerClients::for_tests(http, dir.clone());
        let n = run_once_for_tests(&pool, &clients).await;
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, 1);
        let last_error = last_error.unwrap();
        assert!(last_error.contains("unknown job kind"));
        assert!(last_error.contains("mystery"));

        let again = run_once_for_tests(&pool, &clients).await;
        assert_eq!(again, 0);
    });

    db_test!(stale_running_jobs_can_be_reclaimed, |pool, _dir| {
        let stale = insert_job(
            &pool,
            "probe",
            "running",
            1,
            "now() - interval '1 hour'",
            "now() - interval '1 hour'",
            "{}",
        )
        .await;
        let fresh = insert_job(&pool, "probe", "running", 1, "now()", "now()", "{}").await;
        let exhausted = insert_job(
            &pool,
            "probe",
            "running",
            MAX_ATTEMPTS,
            "now() - interval '1 hour'",
            "now() - interval '1 hour'",
            "{}",
        )
        .await;

        let n = reclaim_stale_jobs(&pool, Duration::from_secs(15 * 60))
            .await
            .unwrap();
        assert_eq!(n, 2);

        let (stale_status, _, stale_error) = job_row(&pool, stale).await;
        assert_eq!(stale_status, "pending");
        assert_eq!(stale_error.as_deref(), Some("reclaimed stale running job"));
        let (fresh_status, _, _) = job_row(&pool, fresh).await;
        assert_eq!(fresh_status, "running");
        let (exhausted_status, _, exhausted_error) = job_row(&pool, exhausted).await;
        assert_eq!(exhausted_status, "failed");
        assert_eq!(
            exhausted_error.as_deref(),
            Some("stopped after max attempts while running")
        );

        let claimed = claim_pending_jobs(&pool, 10).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, stale);
        assert_ne!(claimed[0].id, fresh);
        assert_ne!(claimed[0].id, exhausted);
    });

    db_test!(triage_handler_marks_an_existing_run_done, |pool, dir| {
        let run_id = insert_run(&pool, "closed").await;
        let job_id = enqueue_triage(&pool, run_id).await.unwrap().unwrap();

        let http = state::http_client();
        let clients = WorkerClients::for_tests(http, dir.clone());
        let n = run_once_for_tests(&pool, &clients).await;
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, job_id).await;
        assert_eq!(status, "done");
        assert_eq!(attempts, 1);
        assert!(last_error.is_none());

        let audits: i64 = sqlx::query_scalar(
            r#"
            SELECT count(*) FROM audit_events
            WHERE action = $1 AND entity_type = 'run' AND entity_id = $2
            "#,
        )
        .bind(TRIAGE_CLUSTERED_ACTION)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audits, 1);

        let again = run_once_for_tests(&pool, &clients).await;
        assert_eq!(again, 0);
    });

    db_test!(triage_rejects_a_bad_payload_without_retry, |pool, dir| {
        let missing = insert_job(&pool, KIND_TRIAGE, "pending", 0, "now()", "NULL", "{}").await;
        let malformed = insert_job(
            &pool,
            KIND_TRIAGE,
            "pending",
            0,
            "now()",
            "NULL",
            r#"{"run_id":"not-a-uuid"}"#,
        )
        .await;
        let absent = Uuid::new_v4();
        let missing_run = insert_job(
            &pool,
            KIND_TRIAGE,
            "pending",
            0,
            "now()",
            "NULL",
            &format!(r#"{{"run_id":"{absent}"}}"#),
        )
        .await;

        let http = state::http_client();
        let clients = WorkerClients::for_tests(http, dir.clone());
        let n = run_once_for_tests(&pool, &clients).await;
        assert_eq!(n, 3);

        let (status, attempts, last_error) = job_row(&pool, missing).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, 1);
        assert!(last_error.unwrap().contains("run_id"));

        let (status, _, last_error) = job_row(&pool, malformed).await;
        assert_eq!(status, "failed");
        assert!(last_error.as_ref().is_some_and(|e| !e.is_empty()));

        let (status, _, last_error) = job_row(&pool, missing_run).await;
        assert_eq!(status, "failed");
        assert!(last_error.unwrap().contains("does not exist"));

        make_due(&pool, missing).await;
        make_due(&pool, malformed).await;
        make_due(&pool, missing_run).await;
        let again = run_once_for_tests(&pool, &clients).await;
        assert_eq!(again, 0, "permanent failures must not be claimed again");
    });

    db_test!(retryable_handler_backs_off_then_stops, |pool, dir| {
        let id = insert_job(
            &pool,
            KIND_TEST_ALWAYS_RETRY,
            "pending",
            0,
            "now()",
            "NULL",
            "{}",
        )
        .await;
        let http = state::http_client();
        let clients = WorkerClients::for_tests(http, dir.clone());

        for attempt in 1..MAX_ATTEMPTS {
            let n = run_once_for_tests(&pool, &clients).await;
            assert_eq!(n, 1, "attempt {attempt} should claim the job");
            let (status, attempts, last_error) = job_row(&pool, id).await;
            assert_eq!(status, "pending");
            assert_eq!(attempts, attempt);
            assert_eq!(last_error.as_deref(), Some("database unavailable"));
            let delay = due_in_secs(&pool, id).await;
            let expected = retry_backoff(attempt).as_secs_f64();
            assert!(
                delay > expected - 1.5 && delay <= expected + 0.25,
                "attempt {attempt} delay {delay}s, expected about {expected}s"
            );

            let skipped = run_once_for_tests(&pool, &clients).await;
            assert_eq!(
                skipped, 0,
                "a backed-off job must not be claimed immediately"
            );
            make_due(&pool, id).await;
        }

        let n = run_once_for_tests(&pool, &clients).await;
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, MAX_ATTEMPTS);
        let last_error = last_error.unwrap();
        assert!(last_error.contains("database unavailable"));
        assert!(last_error.contains("stopped after 5 attempts"));

        make_due(&pool, id).await;
        let again = run_once_for_tests(&pool, &clients).await;
        assert_eq!(again, 0);
        let (status, attempts, _) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, MAX_ATTEMPTS);
    });

    db_test!(retryable_handler_succeeds_before_the_cap, |pool, dir| {
        let id = insert_job(
            &pool,
            KIND_TEST_RETRY_THEN_OK,
            "pending",
            0,
            "now()",
            "NULL",
            "{}",
        )
        .await;
        let http = state::http_client();
        let clients = WorkerClients::for_tests(http, dir.clone());

        let n = run_once_for_tests(&pool, &clients).await;
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "pending");
        assert_eq!(attempts, 1);
        assert_eq!(last_error.as_deref(), Some("transient 1"));

        make_due(&pool, id).await;
        run_once_for_tests(&pool, &clients).await;
        let (status, attempts, _) = job_row(&pool, id).await;
        assert_eq!(status, "pending");
        assert_eq!(attempts, 2);

        make_due(&pool, id).await;
        run_once_for_tests(&pool, &clients).await;
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "done");
        assert_eq!(attempts, 3);
        assert!(last_error.is_none());
    });

    db_test!(enqueue_triage_is_idempotent_while_active, |pool, _dir| {
        let run_id = insert_run(&pool, "closed").await;
        let other = insert_run(&pool, "closed").await;
        let (first, second) =
            tokio::join!(enqueue_triage(&pool, run_id), enqueue_triage(&pool, run_id));
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(
            [first, second].iter().filter(|id| id.is_some()).count(),
            1,
            "concurrent closes insert one job: {first:?} {second:?}"
        );

        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind = 'triage' AND dedupe_key = $1",
        )
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 1);

        let payload_run: String = sqlx::query_scalar(
            "SELECT payload->>'run_id' FROM job_queue WHERE kind = 'triage' AND dedupe_key = $1",
        )
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(payload_run, run_id.to_string());

        sqlx::query(
            "UPDATE job_queue SET status = 'running', locked_at = now() WHERE dedupe_key = $1",
        )
        .bind(run_id.to_string())
        .execute(&pool)
        .await
        .unwrap();
        assert!(enqueue_triage(&pool, run_id).await.unwrap().is_none());

        sqlx::query("UPDATE job_queue SET status = 'done', locked_at = NULL WHERE dedupe_key = $1")
            .bind(run_id.to_string())
            .execute(&pool)
            .await
            .unwrap();
        assert!(enqueue_triage(&pool, run_id).await.unwrap().is_some());
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind = 'triage' AND dedupe_key = $1",
        )
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 2);
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE dedupe_key = $1 AND status = 'pending'",
        )
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pending, 1);

        assert!(enqueue_triage(&pool, other).await.unwrap().is_some());
    });

    fn test_config() -> Config {
        Config {
            database_url: "postgres://unused".into(),
            bind_addr: "127.0.0.1:0".into(),
            attachment_dir: std::env::temp_dir(),
            web_dist: None,
            public_url: None,
            oidc_issuer: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            oidc_allowed_domains: vec![],
            bootstrap_admin_email: "admin@suitrun.local".into(),
            bootstrap_admin_password: "adminadmin".into(),
            github_token: None,
            ai: Default::default(),
        }
    }

    async fn read_json(res: axum::response::Response) -> (StatusCode, Value) {
        let status = res.status();
        let bytes = BodyExt::collect(res.into_body())
            .await
            .expect("body")
            .to_bytes();
        if bytes.is_empty() {
            return (status, Value::Null);
        }
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
        let res = app.clone().oneshot(req).await.expect("response");
        read_json(res).await
    }

    fn authed(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"));
        if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            builder.body(Body::from(body.to_string())).unwrap()
        } else {
            builder.body(Body::empty()).unwrap()
        }
    }

    db_test!(closing_a_run_enqueues_one_triage_job, |pool, _dir| {
        let state = AppState::new(pool.clone(), test_config());
        auth::bootstrap_admin(&state).await.expect("admin");
        let app = api::router(state);

        let (status, login) = send(
            &app,
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"email":"admin@suitrun.local","password":"adminadmin"}"#,
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{login}");
        let token = login["token"].as_str().unwrap();

        let key = format!("it{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, project) = send(
            &app,
            authed(
                "POST",
                "/projects",
                token,
                Some(&format!(r#"{{"key":"{key}","name":"Worker"}}"#)),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{project}");
        let project_id = project["id"].as_str().unwrap();

        let (status, run) = send(
            &app,
            authed(
                "POST",
                &format!("/projects/{project_id}/runs"),
                token,
                Some(r#"{"name":"nightly"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{run}");
        let run_id = run["id"].as_str().unwrap().to_string();

        let (status, renamed) = send(
            &app,
            authed(
                "PUT",
                &format!("/runs/{run_id}"),
                token,
                Some(r#"{"name":"nightly-renamed"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{renamed}");
        let jobs_after_rename: i64 =
            sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE dedupe_key = $1")
                .bind(&run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            jobs_after_rename, 0,
            "renaming an open run does not enqueue"
        );

        let (status, closed) = send(
            &app,
            authed(
                "PUT",
                &format!("/runs/{run_id}"),
                token,
                Some(r#"{"status":"closed"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{closed}");
        assert_eq!(closed["status"], "closed");

        let (status, again) = send(
            &app,
            authed(
                "PUT",
                &format!("/runs/{run_id}"),
                token,
                Some(r#"{"status":"closed"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{again}");

        let rows: Vec<(String, String, String)> = sqlx::query_as(
            r#"
            SELECT kind, payload->>'run_id', status
            FROM job_queue
            WHERE dedupe_key = $1
            "#,
        )
        .bind(&run_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "a second close must not insert another job");
        assert_eq!(rows[0].0, "triage");
        assert_eq!(rows[0].1, run_id);
        assert_eq!(rows[0].2, "pending");

        let closed_at: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT closed_at FROM runs WHERE id = $1")
                .bind(Uuid::parse_str(&run_id).unwrap())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(closed_at.is_some());
    });

    #[test]
    fn backoff_doubles_each_attempt() {
        assert_eq!(retry_backoff(1), Duration::from_secs(2));
        assert_eq!(retry_backoff(2), Duration::from_secs(4));
        assert_eq!(retry_backoff(3), Duration::from_secs(8));
        assert_eq!(retry_backoff(4), Duration::from_secs(16));
    }

    #[test]
    fn job_transition_covers_done_fail_retry_and_terminal() {
        assert_eq!(
            job_transition(&Ok(JobOutcome::Done), 1),
            JobTransition {
                status: "done",
                error: None,
                retry_delay: None,
            }
        );
        assert_eq!(
            job_transition::<JobOutcome>(&Err(JobError::permanent("bad")), 1).status,
            "failed"
        );
        let retry = job_transition::<JobOutcome>(&Err(JobError::retry("http")), 1);
        assert_eq!(retry.status, "pending");
        assert_eq!(retry.error.as_deref(), Some("http"));
        assert_eq!(retry.retry_delay, Some(Duration::from_secs(2)));
        let terminal = job_transition::<JobOutcome>(&Err(JobError::retry("http")), MAX_ATTEMPTS);
        assert_eq!(terminal.status, "failed");
        assert!(terminal.error.as_ref().unwrap().contains("stopped after"));
        assert!(terminal.retry_delay.is_none());
    }
}
