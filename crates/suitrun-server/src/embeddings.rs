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
    triage::normalize_text(&parts.join("\n"))
}

#[derive(sqlx::FromRow)]
struct CaseEmbedRow {
    id: Uuid,
    external_key: String,
    title: String,
    summary: String,
}

async fn load_case_embed_row(pool: &PgPool, case_id: Uuid) -> Option<CaseEmbedRow> {
    sqlx::query_as(
        r#"
        SELECT c.id, c.external_key, c.title, COALESCE(cv.summary, '') AS summary
        FROM cases c
        LEFT JOIN case_versions cv ON cv.case_id = c.id AND cv.version = c.current_version
        WHERE c.id = $1
        "#,
    )
    .bind(case_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

/// Embed one case (overwrite). AI off → no-op.
pub async fn embed_case(pool: &PgPool, http: &reqwest::Client, ai: &AiConfig, case_id: Uuid) {
    if !ai.enabled {
        return;
    }
    let Some(row) = load_case_embed_row(pool, case_id).await else {
        return;
    };
    let text = case_embed_source(&row.external_key, &row.title, &row.summary);
    if text.is_empty() {
        return;
    }
    match embed_text(http, ai, &text).await {
        Ok(vec) => {
            if let Err(e) = sqlx::query("UPDATE cases SET embedding = $2 WHERE id = $1")
                .bind(case_id)
                .bind(vec)
                .execute(pool)
                .await
            {
                tracing::warn!(%case_id, error = %e, "case embeddings: store failed");
            }
        }
        Err(e) => tracing::warn!(%case_id, error = %e, "case embeddings: skipped"),
    }
}

/// Embed up to `limit` cases in a project that still lack an embedding. AI off → no-op.
pub async fn embed_cases_backfill(
    pool: &PgPool,
    http: &reqwest::Client,
    ai: &AiConfig,
    project_id: Uuid,
    limit: i64,
) {
    if !ai.enabled {
        return;
    }
    let limit = limit.clamp(1, 200);
    let Ok(rows) = sqlx::query_as::<_, CaseEmbedRow>(
        r#"
        SELECT c.id, c.external_key, c.title, COALESCE(cv.summary, '') AS summary
        FROM cases c
        LEFT JOIN case_versions cv ON cv.case_id = c.id AND cv.version = c.current_version
        WHERE c.project_id = $1 AND c.embedding IS NULL
        ORDER BY c.external_key
        LIMIT $2
        "#,
    )
    .bind(project_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    else {
        tracing::warn!(%project_id, "case embeddings: backfill load failed");
        return;
    };
    for row in rows {
        let text = case_embed_source(&row.external_key, &row.title, &row.summary);
        if text.is_empty() {
            continue;
        }
        match embed_text(http, ai, &text).await {
            Ok(vec) => {
                if let Err(e) = sqlx::query(
                    "UPDATE cases SET embedding = $2 WHERE id = $1 AND embedding IS NULL",
                )
                .bind(row.id)
                .bind(vec)
                .execute(pool)
                .await
                {
                    tracing::warn!(case_id = %row.id, error = %e, "case embeddings: backfill store failed");
                }
            }
            Err(e) => {
                tracing::warn!(case_id = %row.id, error = %e, "case embeddings: backfill skipped");
            }
        }
    }
}
