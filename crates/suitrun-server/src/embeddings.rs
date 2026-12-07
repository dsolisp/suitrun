//! Cluster embeddings for similar-failure search (issue #64).
//!
//! Runs in the triage worker path only. Never blocks result ingest.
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
