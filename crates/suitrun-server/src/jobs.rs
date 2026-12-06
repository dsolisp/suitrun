//! Job queue: transactional claim, per-kind handlers, retry, triage enqueue.
//!
//! Claim commits `pending` → `running` before a handler runs, so a slow handler
//! does not hold the row lock. `FOR UPDATE SKIP LOCKED` stays inside that
//! transaction (issue #15).
//!
//! Retryable handler errors go back to `pending` with `run_at` set in the
//! future and `last_error` stored. After [`MAX_ATTEMPTS`] the row is `failed`
//! and is not claimed again. Unknown kinds and invalid triage payloads fail
//! immediately.
//!
//! Closing a run enqueues one `triage` job. A partial unique index on
//! `(kind, dedupe_key)` keeps a second close from inserting another row while
//! the first is `pending` or `running`. The triage handler validates `run_id`
//! and writes an audit row. Clustering (issue #7) replaces that body later.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Running jobs older than this are returned to `pending` so a crashed worker
/// does not leave them locked. A row that already used [`MAX_ATTEMPTS`] is
/// marked `failed` instead.
pub const STALE_LOCK: Duration = Duration::from_secs(15 * 60);

/// Claims that may run for one job. The claim increments `attempts` before the
/// handler runs, so the fifth failure is terminal.
pub const MAX_ATTEMPTS: i32 = 5;

/// First worker kind. Payload is `{ "run_id": "<uuid>" }`.
pub const KIND_TRIAGE: &str = "triage";

/// Audit action written when triage records that a run is ready.
/// Clustering (issue #7) is not implemented in this handler.
pub const TRIAGE_READY_ACTION: &str = "triage.pending_implementation";

const LAST_ERROR_MAX: usize = 2000;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

#[derive(Debug, Clone)]
pub struct JobContext {
    pub pool: PgPool,
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

impl JobContext {
    fn from_claimed(pool: &PgPool, job: &ClaimedJob) -> Self {
        Self {
            pool: pool.clone(),
            id: job.id,
            kind: job.kind.clone(),
            payload: job.payload.clone(),
            attempts: job.attempts,
        }
    }
}

/// Why a handler did not finish the job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerFault {
    /// Bad payload or a missing run. The worker does not retry these.
    Permanent(String),
    /// Transient failure. Reschedule until [`MAX_ATTEMPTS`].
    Retryable(String),
}

impl HandlerFault {
    pub fn permanent(message: impl Into<String>) -> Self {
        Self::Permanent(message.into())
    }

    pub fn retry(message: impl Into<String>) -> Self {
        Self::Retryable(message.into())
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Permanent(message) | Self::Retryable(message) => message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Done,
    Failed { error: String },
    Retry { error: String, delay: Duration },
}

impl JobOutcome {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed { .. } => "failed",
            Self::Retry { .. } => "retry",
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Done => None,
            Self::Failed { error } | Self::Retry { error, .. } => Some(error),
        }
    }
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

/// Map a handler result to a queue transition. `attempts` is the count already
/// stored by the claim (1 on the first try).
pub fn decide_outcome(attempts: i32, result: Result<(), HandlerFault>) -> JobOutcome {
    match result {
        Ok(()) => JobOutcome::Done,
        Err(HandlerFault::Permanent(error)) => JobOutcome::Failed { error },
        Err(HandlerFault::Retryable(error)) if attempts >= MAX_ATTEMPTS => JobOutcome::Failed {
            error: format!("{error} (stopped after {attempts} attempts)"),
        },
        Err(HandlerFault::Retryable(error)) => JobOutcome::Retry {
            delay: retry_backoff(attempts),
            error,
        },
    }
}

pub type Handler =
    Arc<dyn Fn(JobContext) -> BoxFuture<'static, Result<(), HandlerFault>> + Send + Sync>;

pub fn boxed_handler<F, Fut>(function: F) -> Handler
where
    F: Fn(JobContext) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), HandlerFault>> + Send + 'static,
{
    Arc::new(move |ctx| Box::pin(function(ctx)))
}

/// Dispatch table keyed by `job_queue.kind`.
#[derive(Clone, Default)]
pub struct JobHandlers {
    map: HashMap<String, Handler>,
}

impl JobHandlers {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
        }
    }

    pub fn register(&mut self, kind: impl Into<String>, handler: Handler) {
        self.map.insert(kind.into(), handler);
    }

    /// Handlers shipped with the server. `triage` is a readiness stub until
    /// clustering (issue #7) supplies a real implementation.
    pub fn production() -> Self {
        let mut handlers = Self::new();
        handlers.register(KIND_TRIAGE, boxed_handler(triage_handler));
        handlers
    }

    async fn invoke(&self, ctx: JobContext) -> Result<(), HandlerFault> {
        let kind = ctx.kind.clone();
        match self.map.get(&kind).cloned() {
            Some(handler) => handler(ctx).await,
            None => Err(HandlerFault::permanent(format!(
                "no handler registered for kind '{kind}'"
            ))),
        }
    }
}

/// Insert a `triage` job for `run_id` unless one is already `pending` or `running`.
/// Returns the new id, or `None` when the active row already exists.
pub async fn enqueue_triage<'c, E>(executor: E, run_id: Uuid) -> Result<Option<Uuid>, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    let payload = json!({ "run_id": run_id });
    sqlx::query_scalar(
        r#"
        INSERT INTO job_queue (kind, payload, dedupe_key)
        VALUES ($1, $2, $3)
        ON CONFLICT DO NOTHING
        RETURNING id
        "#,
    )
    .bind(KIND_TRIAGE)
    .bind(&payload)
    .bind(run_id.to_string())
    .fetch_optional(executor)
    .await
}

/// Reclaim stale locks, claim due jobs, and run their handlers.
/// Returns how many jobs were claimed on this pass.
pub async fn run_once(
    pool: &PgPool,
    handlers: &JobHandlers,
    limit: i64,
) -> Result<usize, sqlx::Error> {
    let reclaimed = reclaim_stale_jobs(pool, STALE_LOCK).await?;
    if reclaimed > 0 {
        tracing::warn!(reclaimed, "settled stale running jobs");
    }

    let claimed = claim_pending_jobs(pool, limit).await?;
    let count = claimed.len();
    for job in claimed {
        if let Err(error) = settle_job(pool, handlers, job).await {
            tracing::error!(error = %error, "failed to record job outcome");
        }
    }
    Ok(count)
}

async fn settle_job(
    pool: &PgPool,
    handlers: &JobHandlers,
    job: ClaimedJob,
) -> Result<(), sqlx::Error> {
    let started = Instant::now();
    let run_id = payload_run_id(&job.payload);
    let handler_result = handlers.invoke(JobContext::from_claimed(pool, &job)).await;
    let outcome = decide_outcome(job.attempts, handler_result);
    let updated = finish_claimed_job(pool, job.id, &outcome).await?;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if updated {
        tracing::info!(
            job_id = %job.id,
            kind = %job.kind,
            attempts = job.attempts,
            run_id = run_id.as_deref().unwrap_or("-"),
            duration_ms,
            outcome = outcome.status(),
            error = outcome.error().unwrap_or(""),
            "job finished"
        );
    } else {
        tracing::error!(
            job_id = %job.id,
            kind = %job.kind,
            attempts = job.attempts,
            run_id = run_id.as_deref().unwrap_or("-"),
            duration_ms,
            "job was no longer running when recording the outcome"
        );
    }
    Ok(())
}

fn payload_run_id(payload: &Value) -> Option<String> {
    payload
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Validate `{ "run_id" }` and record that the run is ready for triage.
/// Issue #7 replaces this with clustering. A database error is retryable.
/// A missing or malformed `run_id` is not.
async fn triage_handler(ctx: JobContext) -> Result<(), HandlerFault> {
    let run_id = required_run_id(&ctx.payload)?;
    let project_id: Option<Uuid> = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(&ctx.pool)
        .await
        .map_err(|error| HandlerFault::retry(format!("load run {run_id}: {error}")))?;
    let Some(project_id) = project_id else {
        return Err(HandlerFault::permanent(format!(
            "triage run {run_id} does not exist"
        )));
    };

    let after = json!({
        "run_id": run_id,
        "note": "clustering is not implemented yet; the run is recorded as ready for triage",
        "deferred_issue": 7,
    });
    sqlx::query(
        r#"
        INSERT INTO audit_events (actor_id, action, entity_type, entity_id, project_id, after)
        VALUES (NULL, $1, 'run', $2, $3, $4)
        "#,
    )
    .bind(TRIAGE_READY_ACTION)
    .bind(run_id)
    .bind(project_id)
    .bind(&after)
    .execute(&ctx.pool)
    .await
    .map_err(|error| HandlerFault::retry(format!("audit triage readiness: {error}")))?;
    Ok(())
}

fn required_run_id(payload: &Value) -> Result<Uuid, HandlerFault> {
    let Some(raw) = payload.get("run_id").and_then(Value::as_str) else {
        return Err(HandlerFault::permanent(
            "triage payload requires string run_id".to_string(),
        ));
    };
    Uuid::parse_str(raw)
        .map_err(|_| HandlerFault::permanent(format!("triage payload run_id is not a uuid: {raw}")))
}

/// Claim up to `limit` due jobs. The row lock is held until `running` is committed.
pub async fn claim_pending_jobs(pool: &PgPool, limit: i64) -> Result<Vec<ClaimedJob>, sqlx::Error> {
    claim_pending_jobs_holding(pool, limit, std::future::ready(())).await
}

/// Same as [`claim_pending_jobs`], but polls `hold` while the `FOR UPDATE` locks
/// are still held and before `status` leaves `pending`. Tests use that window to
/// prove a second worker cannot take the same rows. Production passes a ready future.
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

    let rows: Vec<(Uuid, String, Value, i32)> = sqlx::query_as(
        r#"
        SELECT id, kind, payload, attempts
        FROM job_queue
        WHERE status = 'pending' AND run_at <= now()
        ORDER BY run_at, id
        LIMIT $1
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    hold.await;

    let mut claimed = Vec::with_capacity(rows.len());
    for (id, kind, payload, attempts) in rows {
        let attempts = attempts + 1;
        sqlx::query(
            r#"
            UPDATE job_queue
            SET status = 'running',
                locked_at = now(),
                attempts = $2
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(attempts)
        .execute(&mut *tx)
        .await?;
        claimed.push(ClaimedJob {
            id,
            kind,
            payload,
            attempts,
        });
    }

    tx.commit().await?;
    Ok(claimed)
}

/// Record the outcome of a job that this process has already claimed.
/// Returns false when the row is no longer `running`.
pub async fn finish_claimed_job(
    pool: &PgPool,
    id: Uuid,
    outcome: &JobOutcome,
) -> Result<bool, sqlx::Error> {
    let rows = match outcome {
        JobOutcome::Done => sqlx::query(
            r#"
                UPDATE job_queue
                SET status = 'done', last_error = NULL, locked_at = NULL
                WHERE id = $1 AND status = 'running'
                "#,
        )
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected(),
        JobOutcome::Failed { error } => sqlx::query(
            r#"
                UPDATE job_queue
                SET status = 'failed', last_error = $2, locked_at = NULL
                WHERE id = $1 AND status = 'running'
                "#,
        )
        .bind(id)
        .bind(clip_error(error))
        .execute(pool)
        .await?
        .rows_affected(),
        JobOutcome::Retry { error, delay } => {
            let secs = i32::try_from(delay.as_secs()).unwrap_or(i32::MAX);
            sqlx::query(
                r#"
                UPDATE job_queue
                SET status = 'pending',
                    run_at = now() + make_interval(secs => $2),
                    last_error = $3,
                    locked_at = NULL
                WHERE id = $1 AND status = 'running'
                "#,
            )
            .bind(id)
            .bind(secs)
            .bind(clip_error(error))
            .execute(pool)
            .await?
            .rows_affected()
        }
    };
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
    use crate::state::AppState;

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

    fn failing_handler(message: &'static str) -> Handler {
        boxed_handler(move |_ctx| async move { Err(HandlerFault::retry(message)) })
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

    db_test!(unhandled_kind_is_failed_not_done, |pool, _dir| {
        let id = insert_job(&pool, "mystery", "pending", 0, "now()", "NULL", "{}").await;
        let pending_finish = finish_claimed_job(&pool, id, &JobOutcome::Done)
            .await
            .unwrap();
        assert!(
            !pending_finish,
            "finish must not touch a job this worker did not claim"
        );

        let n = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, 1);
        let last_error = last_error.unwrap();
        assert!(last_error.contains("no handler registered"));
        assert!(last_error.contains("mystery"));

        let again = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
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

    db_test!(triage_handler_marks_an_existing_run_done, |pool, _dir| {
        let run_id = insert_run(&pool, "closed").await;
        let job_id = enqueue_triage(&pool, run_id).await.unwrap().unwrap();

        let n = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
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
        .bind(TRIAGE_READY_ACTION)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audits, 1);

        let again = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
        assert_eq!(again, 0);
    });

    db_test!(triage_rejects_a_bad_payload_without_retry, |pool, _dir| {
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

        let n = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
        assert_eq!(n, 3);

        let (status, attempts, last_error) = job_row(&pool, missing).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, 1);
        assert!(last_error.unwrap().contains("run_id"));

        let (status, _, last_error) = job_row(&pool, malformed).await;
        assert_eq!(status, "failed");
        assert!(last_error.unwrap().contains("not a uuid"));

        let (status, _, last_error) = job_row(&pool, missing_run).await;
        assert_eq!(status, "failed");
        assert!(last_error.unwrap().contains("does not exist"));

        make_due(&pool, missing).await;
        make_due(&pool, malformed).await;
        make_due(&pool, missing_run).await;
        let again = run_once(&pool, &JobHandlers::production(), 10)
            .await
            .unwrap();
        assert_eq!(again, 0, "permanent failures must not be claimed again");
    });

    db_test!(retryable_handler_backs_off_then_stops, |pool, _dir| {
        let id = insert_job(&pool, "flaky", "pending", 0, "now()", "NULL", "{}").await;
        let mut handlers = JobHandlers::new();
        handlers.register("flaky", failing_handler("database unavailable"));

        for attempt in 1..MAX_ATTEMPTS {
            let n = run_once(&pool, &handlers, 10).await.unwrap();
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

            let skipped = run_once(&pool, &handlers, 10).await.unwrap();
            assert_eq!(
                skipped, 0,
                "a backed-off job must not be claimed immediately"
            );
            make_due(&pool, id).await;
        }

        let n = run_once(&pool, &handlers, 10).await.unwrap();
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, MAX_ATTEMPTS);
        let last_error = last_error.unwrap();
        assert!(last_error.contains("database unavailable"));
        assert!(last_error.contains("stopped after 5 attempts"));

        make_due(&pool, id).await;
        let again = run_once(&pool, &handlers, 10).await.unwrap();
        assert_eq!(again, 0);
        let (status, attempts, _) = job_row(&pool, id).await;
        assert_eq!(status, "failed");
        assert_eq!(attempts, MAX_ATTEMPTS);
    });

    db_test!(retryable_handler_succeeds_before_the_cap, |pool, _dir| {
        let id = insert_job(&pool, "flaky", "pending", 0, "now()", "NULL", "{}").await;
        let mut handlers = JobHandlers::new();
        handlers.register(
            "flaky",
            boxed_handler(|ctx| async move {
                if ctx.attempts < 3 {
                    Err(HandlerFault::retry(format!("transient {}", ctx.attempts)))
                } else {
                    Ok(())
                }
            }),
        );

        let n = run_once(&pool, &handlers, 10).await.unwrap();
        assert_eq!(n, 1);
        let (status, attempts, last_error) = job_row(&pool, id).await;
        assert_eq!(status, "pending");
        assert_eq!(attempts, 1);
        assert_eq!(last_error.as_deref(), Some("transient 1"));

        make_due(&pool, id).await;
        run_once(&pool, &handlers, 10).await.unwrap();
        let (status, attempts, _) = job_row(&pool, id).await;
        assert_eq!(status, "pending");
        assert_eq!(attempts, 2);

        make_due(&pool, id).await;
        run_once(&pool, &handlers, 10).await.unwrap();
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
            jwt_secret: "test-secret".into(),
            attachment_dir: std::env::temp_dir(),
            web_dist: None,
            oidc_issuer: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            public_url: "http://127.0.0.1".into(),
            bootstrap_admin_email: "admin@suitrun.local".into(),
            bootstrap_admin_password: "adminadmin".into(),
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
        let app = api::router().with_state(state);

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
    fn backoff_doubles_and_terminal_failure_keeps_the_message() {
        assert_eq!(retry_backoff(1), Duration::from_secs(2));
        assert_eq!(retry_backoff(2), Duration::from_secs(4));
        assert_eq!(retry_backoff(3), Duration::from_secs(8));
        assert_eq!(retry_backoff(4), Duration::from_secs(16));

        match decide_outcome(1, Err(HandlerFault::retry("db down"))) {
            JobOutcome::Retry { error, delay } => {
                assert_eq!(error, "db down");
                assert_eq!(delay, Duration::from_secs(2));
            }
            other => panic!("expected retry, got {other:?}"),
        }
        match decide_outcome(MAX_ATTEMPTS, Err(HandlerFault::retry("db down"))) {
            JobOutcome::Failed { error } => {
                assert!(error.contains("db down"));
                assert!(error.contains("stopped after 5 attempts"));
            }
            other => panic!("expected failed, got {other:?}"),
        }
        match decide_outcome(1, Err(HandlerFault::permanent("bad payload"))) {
            JobOutcome::Failed { error } => assert_eq!(error, "bad payload"),
            other => panic!("expected failed, got {other:?}"),
        }
        assert_eq!(decide_outcome(1, Ok(())), JobOutcome::Done);
        assert_eq!(JobOutcome::Done.status(), "done");
        let unknown = HandlerFault::permanent("no handler registered for kind 'mystery'");
        assert!(unknown.message().contains("mystery"));
    }
}
