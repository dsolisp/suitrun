//! Persist failure clusters for a run (issue #7).
//!
//! Idempotent: re-running triage for the same run replaces that run's clusters
//! so `(run_id, signature)` never duplicates.

use chrono::Utc;
use serde_json::json;
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::api::RawFailure;
use crate::fingerprint::{self, representative_text, signature_from_raw, stack_weight};
use crate::flake::{self, FlakeStats};
use crate::jobs::HandlerFault;

#[derive(Debug, Clone, sqlx::FromRow)]
struct FailedResultRow {
    id: Uuid,
    case_id: Uuid,
    env: Option<String>,
    raw_failure: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
struct PreparedMember {
    result_id: Uuid,
    signature: String,
    representative_text: String,
    stack_weight: usize,
    flake: FlakeStats,
}

#[derive(Debug, Clone)]
pub struct TriageSummary {
    pub cluster_count: usize,
    pub member_count: usize,
    pub signatures_written: usize,
}

/// Cluster a run's failed results and write flake_stats. Safe to re-run.
pub async fn triage_run(pool: &PgPool, run_id: Uuid) -> Result<TriageSummary, HandlerFault> {
    let project_id: Option<Uuid> = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| HandlerFault::retry(format!("load run {run_id}: {error}")))?;
    let Some(project_id) = project_id else {
        return Err(HandlerFault::permanent(format!(
            "triage run {run_id} does not exist"
        )));
    };

    let rows: Vec<FailedResultRow> = sqlx::query_as(
        r#"
        SELECT r.id, t.case_id, r.env, r.raw_failure
        FROM results r
        JOIN tests t ON t.id = r.test_id
        WHERE t.run_id = $1
          AND r.status = 'failed'
        ORDER BY r.created_at, r.id
        "#,
    )
    .bind(run_id)
    .fetch_all(pool)
    .await
    .map_err(|error| HandlerFault::retry(format!("load failed results: {error}")))?;

    let now = Utc::now();
    let mut prepared = Vec::with_capacity(rows.len());
    for row in rows {
        let raw = match row.raw_failure {
            Some(value) if !value.is_null() => serde_json::from_value::<RawFailure>(value)
                .map_err(|error| {
                    HandlerFault::retry(format!("parse raw_failure for {}: {error}", row.id))
                })?,
            _ => RawFailure {
                failure_type: None,
                message: None,
                stack: None,
                stdout: None,
                stderr: None,
            },
        };
        let signature = match signature_from_raw(&raw) {
            Some(sig) => sig,
            None => fingerprint::hash_canonical(&format!("result:{}", row.id)),
        };
        let flake = flake::flake_for_case(pool, project_id, row.case_id, row.env.as_deref(), now)
            .await
            .map_err(|error| HandlerFault::retry(format!("flake stats: {error}")))?;
        prepared.push(PreparedMember {
            result_id: row.id,
            signature,
            representative_text: representative_text(&raw),
            stack_weight: stack_weight(&raw),
            flake,
        });
    }

    let mut groups: BTreeMap<String, Vec<&PreparedMember>> = BTreeMap::new();
    for member in &prepared {
        groups
            .entry(member.signature.clone())
            .or_default()
            .push(member);
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| HandlerFault::retry(format!("begin triage tx: {error}")))?;

    let mut signatures_written = 0usize;
    for member in &prepared {
        let updated = sqlx::query(
            r#"
            UPDATE results
            SET error_signature = $2
            WHERE id = $1
              AND (error_signature IS DISTINCT FROM $2)
            "#,
        )
        .bind(member.result_id)
        .bind(&member.signature)
        .execute(&mut *tx)
        .await
        .map_err(|error| HandlerFault::retry(format!("write error_signature: {error}")))?
        .rows_affected();
        signatures_written += updated as usize;
    }

    sqlx::query("DELETE FROM result_clusters WHERE run_id = $1")
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| HandlerFault::retry(format!("clear clusters: {error}")))?;

    let mut cluster_count = 0usize;
    let mut member_count = 0usize;

    for (signature, members) in groups {
        let representative = members
            .iter()
            .min_by_key(|m| (m.stack_weight, m.result_id))
            .copied()
            .expect("non-empty group");
        let member_stats: Vec<FlakeStats> = members.iter().map(|m| m.flake.clone()).collect();
        let flake_stats = flake::merge_cluster_flake(&member_stats);

        let cluster_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO result_clusters (
                run_id, project_id, signature, size,
                representative_result_id, representative_text, flake_stats
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING id
            "#,
        )
        .bind(run_id)
        .bind(project_id)
        .bind(&signature)
        .bind(members.len() as i32)
        .bind(representative.result_id)
        .bind(&representative.representative_text)
        .bind(flake_stats.to_json())
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| HandlerFault::retry(format!("insert cluster: {error}")))?;

        for member in &members {
            sqlx::query(
                r#"
                INSERT INTO result_cluster_members (cluster_id, result_id)
                VALUES ($1, $2)
                "#,
            )
            .bind(cluster_id)
            .bind(member.result_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| HandlerFault::retry(format!("insert cluster member: {error}")))?;
            member_count += 1;
        }
        cluster_count += 1;
    }

    let after = json!({
        "run_id": run_id,
        "cluster_count": cluster_count,
        "member_count": member_count,
        "signatures_written": signatures_written,
    });
    sqlx::query(
        r#"
        INSERT INTO audit_events (actor_id, action, entity_type, entity_id, project_id, after)
        VALUES (NULL, 'triage.clustered', 'run', $1, $2, $3)
        "#,
    )
    .bind(run_id)
    .bind(project_id)
    .bind(&after)
    .execute(&mut *tx)
    .await
    .map_err(|error| HandlerFault::retry(format!("audit triage: {error}")))?;

    tx.commit()
        .await
        .map_err(|error| HandlerFault::retry(format!("commit triage: {error}")))?;

    Ok(TriageSummary {
        cluster_count,
        member_count,
        signatures_written,
    })
}
