//! Cluster embeddings for similar-failure search (issue #64).
//!
//! Runs in the triage worker path only. Never blocks result ingest.
//! With AI off this module is a no-op and `similar` returns `{disabled:true,items:[]}`.

use pgvector::Vector;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::config::AiConfig;
use crate::labeling::AdapterError;
use crate::triage;

/// Fixed column dimension for `result_clusters.embedding`.
/// Matches Ollama `nomic-embed-text` (default `SUITRUN_AI_EMBEDDING_MODEL`).
pub const EMBEDDING_DIM: usize = 768;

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
    let mut req = http
        .post(format!("{}/embeddings", ai.base_url))
        .timeout(ai.timeout)
        .json(&json!({
            "model": ai.embedding_model,
            "input": text,
        }));
    if let Some(key) = ai.api_key.as_deref() {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let bytes = resp.bytes().await?;
    if !status.is_success() {
        return Err(AdapterError::Status {
            status,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        });
    }
    let parsed: EmbeddingResponse = serde_json::from_slice(&bytes)?;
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
pub async fn similar_clusters(
    pool: &PgPool,
    cluster_id: Uuid,
    limit: i64,
) -> Result<Option<Vec<(Uuid, Uuid, String, i32, String, f64)>>, sqlx::Error> {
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
    let rows: Vec<(Uuid, Uuid, String, i32, String, f64)> = sqlx::query_as(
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
