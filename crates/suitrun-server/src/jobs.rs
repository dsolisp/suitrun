//! Transactional `job_queue` claim.
//!
//! `FOR UPDATE` lasts until the transaction commits. The previous worker ran
//! that select on the pool, so PostgreSQL released the lock at the end of the
//! statement and two workers could take the same row.
//!
//! This module claims rows (`pending` → `running`) and commits before any
//! handler runs. Kind handlers, retry backoff, and a per-run triage enqueue
//! belong to issue #6. Until a handler is registered, a claimed job is marked
//! `failed` instead of `done`.

use std::future::Future;
use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// Running jobs older than this are returned to `pending` so a crashed worker
/// does not leave them locked forever. Handlers in #6 can choose a different budget.
pub const STALE_LOCK: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Done,
    Failed { error: String },
}

impl JobOutcome {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Done => None,
            Self::Failed { error } => Some(error),
        }
    }
}

/// No kind handlers are registered yet (issue #6).
pub fn outcome_for_kind(kind: &str) -> JobOutcome {
    JobOutcome::Failed {
        error: format!("no handler registered for kind '{kind}'"),
    }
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
                SET status = 'done', last_error = NULL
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
                SET status = 'failed', last_error = $2
                WHERE id = $1 AND status = 'running'
                "#,
        )
        .bind(id)
        .bind(error)
        .execute(pool)
        .await?
        .rows_affected(),
    };
    Ok(rows == 1)
}

/// Move `running` rows whose lock is older than `older_than` back to `pending`.
pub async fn reclaim_stale_jobs(pool: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    let secs = i32::try_from(older_than.as_secs()).unwrap_or(i32::MAX);
    let rows = sqlx::query(
        r#"
        UPDATE job_queue
        SET status = 'pending',
            run_at = now(),
            last_error = 'reclaimed stale running job'
        WHERE status = 'running'
          AND locked_at IS NOT NULL
          AND locked_at < now() - make_interval(secs => $1)
        "#,
    )
    .bind(secs)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn insert_job(
        pool: &PgPool,
        status: &str,
        run_at_sql: &str,
        locked_at_sql: &str,
    ) -> Uuid {
        sqlx::query_scalar(&format!(
            r#"
            INSERT INTO job_queue (kind, payload, status, attempts, run_at, locked_at)
            VALUES ('triage', '{{"run_id":"00000000-0000-4000-8000-000000000099"}}'::jsonb, $1, 0, {run_at_sql}, {locked_at_sql})
            RETURNING id
            "#
        ))
        .bind(status)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    db_test!(claim_holds_locks_until_status_changes, |pool, _dir| {
        let a = insert_job(&pool, "pending", "now()", "NULL").await;
        let b = insert_job(&pool, "pending", "now()", "NULL").await;
        let c = insert_job(&pool, "pending", "now()", "NULL").await;
        let future = insert_job(&pool, "pending", "now() + interval '1 day'", "NULL").await;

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
        let id = insert_job(&pool, "pending", "now()", "NULL").await;
        let pending_finish = finish_claimed_job(&pool, id, &JobOutcome::Done)
            .await
            .unwrap();
        assert!(
            !pending_finish,
            "finish must not touch a job this worker did not claim"
        );

        let claimed = claim_pending_jobs(&pool, 10).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, id);
        assert_eq!(claimed[0].attempts, 1);

        let outcome = outcome_for_kind(&claimed[0].kind);
        assert_eq!(outcome.status(), "failed");
        assert!(finish_claimed_job(&pool, id, &outcome).await.unwrap());

        let (status, last_error): (String, String) =
            sqlx::query_as("SELECT status, last_error FROM job_queue WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "failed");
        assert!(last_error.contains("no handler registered"));
        assert!(last_error.contains("triage"));

        let again = claim_pending_jobs(&pool, 10).await.unwrap();
        assert!(again.is_empty());
    });

    db_test!(stale_running_jobs_can_be_reclaimed, |pool, _dir| {
        let stale = insert_job(
            &pool,
            "running",
            "now() - interval '1 hour'",
            "now() - interval '1 hour'",
        )
        .await;
        let fresh = insert_job(&pool, "running", "now()", "now()").await;

        let n = reclaim_stale_jobs(&pool, Duration::from_secs(15 * 60))
            .await
            .unwrap();
        assert_eq!(n, 1);

        let stale_status: String = sqlx::query_scalar("SELECT status FROM job_queue WHERE id = $1")
            .bind(stale)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stale_status, "pending");
        let fresh_status: String = sqlx::query_scalar("SELECT status FROM job_queue WHERE id = $1")
            .bind(fresh)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(fresh_status, "running");

        let claimed = claim_pending_jobs(&pool, 10).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, stale);
        assert_ne!(claimed[0].id, fresh);
    });

    #[test]
    fn outcome_mentions_the_kind() {
        let outcome = outcome_for_kind("triage");
        match outcome {
            JobOutcome::Failed { error } => {
                assert!(error.contains("triage"));
                assert!(error.contains("no handler"));
            }
            JobOutcome::Done => panic!("unhandled kinds must not be marked done"),
        }
    }
}
