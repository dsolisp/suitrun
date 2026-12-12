//! Cluster embeddings for similar-failure search (issue #64) and case
//! embeddings for semantic recommend (issue #111).
//!
//! Worker-only writes. Never blocks result ingest or case HTTP writes.
//! With AI off this module is a no-op and `similar` returns `{disabled:true,items:[]}`.

use pgvector::Vector;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::labeling::{self, AdapterError};
use crate::triage;

/// Fixed column dimension for `result_clusters.embedding`.
/// Matches Ollama `nomic-embed-text` (default `SUITRUN_AI_EMBEDDING_MODEL`).
pub const EMBEDDING_DIM: usize = 768;

/// Max cases scanned per backfill job before continuing with a new job.
pub const CASE_BACKFILL_BATCH: i64 = 100;

/// Failures newer than this are skipped by backfill; older ones are retried.
pub const EMBED_FAIL_COOLDOWN: &str = "24 hours";

#[cfg(test)]
static TEST_BACKFILL_BATCH: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(CASE_BACKFILL_BATCH);

/// Batch size used by the backfill worker (overridable in tests).
pub fn backfill_batch_size() -> i64 {
    #[cfg(test)]
    {
        TEST_BACKFILL_BATCH.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        CASE_BACKFILL_BATCH
    }
}

#[cfg(test)]
pub fn set_backfill_batch_for_tests(n: i64) {
    TEST_BACKFILL_BATCH.store(n, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct SimilarCluster {
    pub id: Uuid,
    pub run_id: Uuid,
    pub signature: String,
    pub size: i32,
    pub representative_text: String,
    /// Cosine distance (0 = identical direction).
    pub distance: f64,
}

#[derive(Debug, Deserialize)]
struct EmbeddingResponse {
    data: Vec<EmbeddingData>,
}

#[derive(Debug, Deserialize)]
struct EmbeddingData {
    embedding: Vec<f32>,
}

/// OpenAI-compatible `POST /embeddings`.
pub(crate) async fn embed_text(
    http: &reqwest::Client,
    ai: &AiConfig,
    text: &str,
) -> Result<Vector, AdapterError> {
    let raw = labeling::post_json(
        http,
        ai,
        "/embeddings",
        json!({
            "model": ai.embedding_model,
            "input": text,
        }),
    )
    .await?;
    let parsed: EmbeddingResponse = serde_json::from_value(raw)?;
    let values = parsed
        .data
        .into_iter()
        .next()
        .map(|d| d.embedding)
        .ok_or(AdapterError::MissingContent)?;
    if values.len() != EMBEDDING_DIM {
        return Err(AdapterError::BadEmbeddingDim {
            got: values.len(),
            expected: EMBEDDING_DIM,
        });
    }
    Ok(Vector::from(values))
}

#[derive(sqlx::FromRow)]
struct ClusterEmbedRow {
    id: Uuid,
    representative_text: String,
}

/// Embed clusters for a run that still lack an embedding. AI off → no-op.
pub async fn embed_run(pool: &PgPool, http: &reqwest::Client, ai: &AiConfig, run_id: Uuid) {
    if !ai.enabled {
        return;
    }
    let Ok(clusters) = sqlx::query_as::<_, ClusterEmbedRow>(
        "SELECT id, representative_text FROM result_clusters \
         WHERE run_id = $1 AND embedding IS NULL \
         ORDER BY size DESC, signature",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await
    else {
        tracing::warn!(%run_id, "embeddings: load clusters failed");
        return;
    };
    for c in clusters {
        let text = triage::normalize_text(&c.representative_text);
        if text.is_empty() {
            continue;
        }
        match embed_text(http, ai, &text).await {
            Ok(vec) => {
                if let Err(e) = sqlx::query(
                    "UPDATE result_clusters SET embedding = $2 WHERE id = $1 AND embedding IS NULL",
                )
                .bind(c.id)
                .bind(vec)
                .execute(pool)
                .await
                {
                    tracing::warn!(%run_id, cluster_id = %c.id, error = %e, "embeddings: store failed");
                }
            }
            Err(e) => {
                tracing::warn!(%run_id, cluster_id = %c.id, error = %e, "embeddings: skipped");
            }
        }
    }
}

/// Nearest clusters in the same project by cosine distance. Excludes `cluster_id`.
/// `None` if the source cluster does not exist. Clamps `limit` to 1..=50.
pub async fn similar_clusters(
    pool: &PgPool,
    cluster_id: Uuid,
    limit: i64,
) -> Result<Option<Vec<SimilarCluster>>, sqlx::Error> {
    let Some(row) = sqlx::query_as::<_, (Uuid, Option<Vector>)>(
        "SELECT project_id, embedding FROM result_clusters WHERE id = $1",
    )
    .bind(cluster_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let (project_id, Some(embedding)) = row else {
        return Ok(Some(Vec::new()));
    };
    let limit = limit.clamp(1, 50);
    let rows = sqlx::query_as::<_, SimilarCluster>(
        r#"
        SELECT c.id, c.run_id, c.signature, c.size, c.representative_text,
               (c.embedding <=> $1)::float8 AS distance
        FROM result_clusters c
        WHERE c.project_id = $2
          AND c.id <> $3
          AND c.embedding IS NOT NULL
        ORDER BY c.embedding <=> $1
        LIMIT $4
        "#,
    )
    .bind(embedding)
    .bind(project_id)
    .bind(cluster_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(Some(rows))
}

/// Text embedded for a case: title + external_key (+ latest summary when present).
/// Redacts secrets; does **not** run fingerprint `normalize_text` (that collapses paths).
pub(crate) fn case_embed_source(external_key: &str, title: &str, summary: &str) -> String {
    let mut parts = Vec::with_capacity(3);
    let title = title.trim();
    let key = external_key.trim();
    let summary = summary.trim();
    if !title.is_empty() {
        parts.push(title);
    }
    if !key.is_empty() {
        parts.push(key);
    }
    if !summary.is_empty() {
        parts.push(summary);
    }
    triage::redact_text(&parts.join("\n"))
}

#[derive(sqlx::FromRow)]
struct CaseEmbedRow {
    id: Uuid,
    external_key: String,
    title: String,
    summary: String,
}

const CASE_EMBED_SELECT: &str = r#"
    SELECT c.id, c.external_key, c.title, COALESCE(cv.summary, '') AS summary
    FROM cases c
    LEFT JOIN case_versions cv ON cv.case_id = c.id AND cv.version = c.current_version
"#;

async fn load_case_embed_row(pool: &PgPool, case_id: Uuid) -> Option<CaseEmbedRow> {
    sqlx::query_as(&format!("{CASE_EMBED_SELECT} WHERE c.id = $1"))
        .bind(case_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

async fn mark_case_embed_failed(pool: &PgPool, case_id: Uuid) {
    if let Err(e) = sqlx::query(
        "UPDATE cases SET embedding_failed_at = now() WHERE id = $1 AND embedding IS NULL",
    )
    .bind(case_id)
    .execute(pool)
    .await
    {
        tracing::warn!(%case_id, error = %e, "case embeddings: mark failed_at failed");
    }
}

async fn store_case_embedding(
    pool: &PgPool,
    http: &reqwest::Client,
    ai: &AiConfig,
    row: &CaseEmbedRow,
    only_if_null: bool,
) -> bool {
    let text = case_embed_source(&row.external_key, &row.title, &row.summary);
    if text.is_empty() {
        mark_case_embed_failed(pool, row.id).await;
        return false;
    }
    match embed_text(http, ai, &text).await {
        Ok(vec) => {
            let sql = if only_if_null {
                "UPDATE cases SET embedding = $2, embedding_failed_at = NULL \
                 WHERE id = $1 AND embedding IS NULL"
            } else {
                "UPDATE cases SET embedding = $2, embedding_failed_at = NULL WHERE id = $1"
            };
            if let Err(e) = sqlx::query(sql).bind(row.id).bind(vec).execute(pool).await {
                tracing::warn!(case_id = %row.id, error = %e, "case embeddings: store failed");
                mark_case_embed_failed(pool, row.id).await;
                return false;
            }
            true
        }
        Err(e) => {
            tracing::warn!(case_id = %row.id, error = %e, "case embeddings: skipped");
            mark_case_embed_failed(pool, row.id).await;
            false
        }
    }
}

/// Embed one case (overwrite). AI off → no-op.
pub async fn embed_case(pool: &PgPool, http: &reqwest::Client, ai: &AiConfig, case_id: Uuid) {
    if !ai.enabled {
        return;
    }
    let Some(row) = load_case_embed_row(pool, case_id).await else {
        return;
    };
    let _ = store_case_embedding(pool, http, ai, &row, false).await;
}

/// Result of one backfill batch.
#[derive(Debug, Clone, Copy)]
pub struct BackfillBatch {
    pub scanned: usize,
}

/// Embed up to `limit` NULL-embedding cases eligible for retry.
/// Skips failures newer than [`EMBED_FAIL_COOLDOWN`] (cleared on content change / success).
/// AI off → empty batch.
pub async fn embed_cases_backfill(
    pool: &PgPool,
    http: &reqwest::Client,
    ai: &AiConfig,
    project_id: Uuid,
    limit: i64,
) -> BackfillBatch {
    if !ai.enabled {
        return BackfillBatch { scanned: 0 };
    }
    let limit = limit.clamp(1, 200);
    let Ok(rows) = sqlx::query_as::<_, CaseEmbedRow>(&format!(
        "{CASE_EMBED_SELECT}
        WHERE c.project_id = $1
          AND c.embedding IS NULL
          AND (c.embedding_failed_at IS NULL
               OR c.embedding_failed_at < now() - interval '{EMBED_FAIL_COOLDOWN}')
        ORDER BY c.id
        LIMIT $2"
    ))
    .bind(project_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    else {
        tracing::warn!(%project_id, "case embeddings: backfill load failed");
        return BackfillBatch { scanned: 0 };
    };
    let scanned = rows.len();
    for row in &rows {
        // Failures set embedding_failed_at; cooldown keeps them out of the next pass.
        let _ = store_case_embedding(pool, http, ai, row, true).await;
    }
    BackfillBatch { scanned }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn case_embed_source_keeps_deep_paths() {
        let path = "apps/web/src/pages/checkout/PaymentForm.tsx";
        let out = case_embed_source("KEY-1", path, "covers checkout PaymentForm");
        assert!(
            out.contains(path) || out.contains("checkout/PaymentForm.tsx"),
            "path segments must survive: {out}"
        );
        assert!(
            !out.contains("<PATH>"),
            "must not fingerprint-normalize: {out}"
        );
        assert!(out.contains("KEY-1"), "{out}");
    }
}
