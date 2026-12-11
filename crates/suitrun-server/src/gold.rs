//! Shared gold-eval item schema (issues #11 / #114).
//!
//! One schema for fixtures, export, and `load_jsonl` — never duplicate fields.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use suitrun_api_types::RawFailure;
use uuid::Uuid;

use crate::error::AppResult;
use crate::labeling::Label;
use crate::triage;

/// Prior status row optionally attached to a gold item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldHistoryRow {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

/// One human-reviewed (or fixture) failure used by triage eval / export.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoldItem {
    pub id: String,
    /// Expected cluster bucket (same key ⇒ same signature after normalize).
    pub cluster_key: String,
    pub raw_failure: RawFailure,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_snippet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<GoldHistoryRow>>,
    /// Human ground truth.
    pub label: Label,
    /// Model prediction stand-in (fixture) or latest model label (export).
    pub mock_label: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Parse NDJSON gold lines (empty lines skipped).
pub fn load_jsonl(text: &str) -> Result<Vec<GoldItem>, String> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i, line.trim()))
        .filter(|(_, line)| !line.is_empty())
        .map(|(i, line)| {
            serde_json::from_str(line).map_err(|e| format!("gold.jsonl line {}: {e}", i + 1))
        })
        .collect()
}

/// Env override for offline/live eval gold path (`SUITRUN_GOLD_PATH`).
pub const GOLD_PATH_ENV: &str = "SUITRUN_GOLD_PATH";

/// Soft cap for `GET …/triage/gold.jsonl?limit=`.
pub const EXPORT_LIMIT_MAX: i64 = 5_000;

/// Default page size when `limit` is omitted.
pub const EXPORT_LIMIT_DEFAULT: i64 = 1_000;

/// Load gold items from `SUITRUN_GOLD_PATH` when set, else `fallback` text.
pub fn load_gold_or_fallback(fallback: &str) -> Result<Vec<GoldItem>, String> {
    if let Ok(path) = std::env::var(GOLD_PATH_ENV) {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("read {GOLD_PATH_ENV}={path}: {e}"))?;
        return load_jsonl(&text);
    }
    load_jsonl(fallback)
}

#[derive(Debug, sqlx::FromRow)]
struct ExportRow {
    label_id: Uuid,
    signature: String,
    representative_text: String,
    raw_failure: Option<serde_json::Value>,
    human_label: Label,
    rationale: String,
    model_label: Option<Label>,
}

/// Build NDJSON of human-labeled clusters for a project (empty string when none).
pub async fn export_project_jsonl(
    pool: &PgPool,
    project_id: Uuid,
    since: Option<DateTime<Utc>>,
    limit: i64,
) -> AppResult<String> {
    let limit = limit.clamp(1, EXPORT_LIMIT_MAX);
    let rows: Vec<ExportRow> = sqlx::query_as(
        r#"
        SELECT
          h.id AS label_id,
          c.signature,
          COALESCE(c.representative_text, '') AS representative_text,
          (
            SELECT r.raw_failure
            FROM result_cluster_members m
            JOIN results r ON r.id = m.result_id
            WHERE m.cluster_id = c.id
            ORDER BY r.created_at ASC, r.id ASC
            LIMIT 1
          ) AS raw_failure,
          h.label AS human_label,
          COALESCE(h.rationale, '') AS rationale,
          (
            SELECT m.label
            FROM cluster_labels m
            WHERE m.cluster_id = c.id AND m.source = 'model'
            ORDER BY m.created_at DESC, m.id DESC
            LIMIT 1
          ) AS model_label
        FROM cluster_labels h
        JOIN result_clusters c ON c.id = h.cluster_id
        WHERE c.project_id = $1
          AND h.source = 'human'
          AND ($2::timestamptz IS NULL OR h.created_at >= $2)
        ORDER BY h.created_at DESC, h.id DESC
        LIMIT $3
        "#,
    )
    .bind(project_id)
    .bind(since)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut out = String::new();
    for row in rows {
        let raw = row
            .raw_failure
            .and_then(|v| serde_json::from_value::<RawFailure>(v).ok())
            .unwrap_or_default();
        let raw_failure = triage::redact_raw_failure(&raw);
        let log_snippet = {
            let text = if row.representative_text.trim().is_empty() {
                triage::representative_text(&raw_failure)
            } else {
                triage::redact_text(&row.representative_text)
            };
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        };
        let notes = {
            let n = triage::redact_text(&row.rationale);
            let t = n.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };
        let item = GoldItem {
            id: row.label_id.to_string(),
            cluster_key: row.signature,
            raw_failure,
            log_snippet,
            history: None,
            label: row.human_label,
            mock_label: row.model_label.unwrap_or(row.human_label),
            notes,
        };
        let line = serde_json::to_string(&item)
            .map_err(|e| crate::error::AppError::Anyhow(anyhow::anyhow!("gold serialize: {e}")))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}
