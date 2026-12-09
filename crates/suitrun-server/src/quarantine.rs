//! Opt-in CI quarantine policy (issue #67).
//!
//! Approved entries live in `result_quarantines`. MCP drafts stay on
//! `cluster_quarantine_suggestions`. Matching is `(case_id, signature)`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::audit;
use crate::error::{AppError, AppResult};

pub const QUARANTINE_CREATE_ACTION: &str = "triage.quarantine.create";
pub const QUARANTINE_RELEASE_ACTION: &str = "triage.quarantine.release";
pub const AUTO_RELEASE_PASSES: i64 = 3;
pub const STATUS_QUARANTINED: &str = "quarantined";

#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct QuarantineRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub case_id: Uuid,
    pub signature: String,
    pub reason: String,
    pub owner_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Rewrite `failed` → `quarantined` when policy is on and an active entry matches.
///
/// `signature` must be the clustering signature (`signature_from_raw` of the
/// redacted raw_failure), never a client-supplied `error_signature`.
pub async fn effective_status(
    pool: &PgPool,
    project_id: Uuid,
    case_id: Uuid,
    status: &str,
    signature: Option<&str>,
) -> AppResult<String> {
    if status != "failed" {
        return Ok(status.to_string());
    }
    let Some(signature) = signature.filter(|s| !s.is_empty()) else {
        return Ok(status.to_string());
    };
    let matched: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS(
            SELECT 1
            FROM result_quarantines q
            JOIN projects p ON p.id = q.project_id
            WHERE q.project_id = $1
              AND q.case_id = $2
              AND q.signature = $3
              AND q.released_at IS NULL
              AND q.expires_at > now()
              AND p.quarantine_policy_enabled
        )
        "#,
    )
    .bind(project_id)
    .bind(case_id)
    .bind(signature)
    .fetch_one(pool)
    .await?;
    if matched {
        Ok(STATUS_QUARANTINED.to_string())
    } else {
        Ok(status.to_string())
    }
}

/// True when policy is on and the case has an unreleased, unexpired quarantine.
async fn case_has_active_quarantine(
    pool: &PgPool,
    project_id: Uuid,
    case_id: Uuid,
) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        r#"
        SELECT EXISTS(
            SELECT 1
            FROM result_quarantines q
            JOIN projects p ON p.id = q.project_id
            WHERE q.project_id = $1
              AND q.case_id = $2
              AND q.released_at IS NULL
              AND q.expires_at > now()
              AND p.quarantine_policy_enabled
        )
        "#,
    )
    .bind(project_id)
    .bind(case_id)
    .fetch_one(pool)
    .await?)
}

/// After a pass, release active entries for the case when the last N results are passes.
pub async fn note_pass(
    pool: &PgPool,
    project_id: Uuid,
    case_id: Uuid,
    actor_id: Uuid,
) -> AppResult<()> {
    // Skip the history join when policy is off or the case has nothing to release.
    if !case_has_active_quarantine(pool, project_id, case_id).await? {
        return Ok(());
    }

    #[cfg(test)]
    crate::query_counters::PASS_HISTORY_QUERIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    let recent: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT r.status
        FROM results r
        JOIN tests t ON t.id = r.test_id
        JOIN runs run ON run.id = t.run_id
        WHERE run.project_id = $1 AND t.case_id = $2
        ORDER BY r.created_at DESC, r.id DESC
        LIMIT $3
        "#,
    )
    .bind(project_id)
    .bind(case_id)
    .bind(AUTO_RELEASE_PASSES)
    .fetch_all(pool)
    .await?;
    if recent.len() as i64 != AUTO_RELEASE_PASSES || recent.iter().any(|s| s != "passed") {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        UPDATE result_quarantines
        SET released_at = now(), release_reason = 'auto_pass'
        WHERE project_id = $1 AND case_id = $2 AND released_at IS NULL
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(case_id)
    .fetch_all(&mut *tx)
    .await?;
    for id in ids {
        audit::insert_event(
            &mut *tx,
            Some(actor_id),
            QUARANTINE_RELEASE_ACTION,
            "quarantine",
            id,
            Some(project_id),
            json!({
                "case_id": case_id,
                "reason": "auto_pass",
                "passes": AUTO_RELEASE_PASSES,
            }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn create_for_cluster(
    pool: &PgPool,
    actor_id: Uuid,
    cluster_id: Uuid,
    reason: &str,
    owner_id: Uuid,
    expires_at: DateTime<Utc>,
) -> AppResult<Vec<QuarantineRecord>> {
    if expires_at <= Utc::now() {
        return Err(AppError::BadRequest(
            "expires_at must be in the future".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, String)> =
        sqlx::query_as("SELECT project_id, signature FROM result_clusters WHERE id = $1")
            .bind(cluster_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((project_id, signature)) = row else {
        return Err(AppError::NotFound);
    };
    let case_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT t.case_id
        FROM result_cluster_members m
        JOIN results r ON r.id = m.result_id
        JOIN tests t ON t.id = r.test_id
        WHERE m.cluster_id = $1
        "#,
    )
    .bind(cluster_id)
    .fetch_all(&mut *tx)
    .await?;
    if case_ids.is_empty() {
        return Err(AppError::BadRequest(
            "cluster has no case members to quarantine".into(),
        ));
    }

    let mut created = Vec::with_capacity(case_ids.len());
    for case_id in case_ids {
        let rec = sqlx::query_as::<_, QuarantineRecord>(
            r#"
            INSERT INTO result_quarantines (
                project_id, case_id, signature, reason, owner_id, created_by, expires_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (project_id, case_id, signature) WHERE (released_at IS NULL)
            DO UPDATE SET
                reason = EXCLUDED.reason,
                owner_id = EXCLUDED.owner_id,
                created_by = EXCLUDED.created_by,
                expires_at = EXCLUDED.expires_at,
                created_at = now()
            RETURNING id, project_id, case_id, signature, reason, owner_id, expires_at, created_at
            "#,
        )
        .bind(project_id)
        .bind(case_id)
        .bind(&signature)
        .bind(reason.trim())
        .bind(owner_id)
        .bind(actor_id)
        .bind(expires_at)
        .fetch_one(&mut *tx)
        .await?;
        audit::insert_event(
            &mut *tx,
            Some(actor_id),
            QUARANTINE_CREATE_ACTION,
            "quarantine",
            rec.id,
            Some(project_id),
            json!({
                "cluster_id": cluster_id,
                "case_id": case_id,
                "signature": signature,
                "owner_id": owner_id,
                "expires_at": expires_at,
                "reason": reason.trim(),
            }),
        )
        .await?;
        created.push(rec);
    }
    tx.commit().await?;
    Ok(created)
}

pub async fn active_for_cluster(
    pool: &PgPool,
    cluster_id: Uuid,
) -> AppResult<Vec<QuarantineRecord>> {
    Ok(sqlx::query_as(
        r#"
        SELECT q.id, q.project_id, q.case_id, q.signature, q.reason, q.owner_id,
               q.expires_at, q.created_at
        FROM result_quarantines q
        WHERE q.released_at IS NULL
          AND q.expires_at > now()
          AND EXISTS (
              SELECT 1
              FROM result_clusters c
              JOIN result_cluster_members m ON m.cluster_id = c.id
              JOIN results r ON r.id = m.result_id
              JOIN tests t ON t.id = r.test_id
              WHERE c.id = $1
                AND c.project_id = q.project_id
                AND c.signature = q.signature
                AND t.case_id = q.case_id
          )
        ORDER BY q.created_at DESC
        "#,
    )
    .bind(cluster_id)
    .fetch_all(pool)
    .await?)
}

/// Failed tests on a run that are not quarantined (blocking for strict CI when policy on).
pub async fn blocking_failure_count(pool: &PgPool, run_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM tests
        WHERE run_id = $1 AND latest_status = 'failed'
        "#,
    )
    .bind(run_id)
    .fetch_one(pool)
    .await?)
}
