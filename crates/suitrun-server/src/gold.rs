//! Shared gold-eval item schema (issues #11 / #114).
//!
//! One schema for fixtures, export, and `load_jsonl` — never duplicate fields.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use suitrun_api_types::RawFailure;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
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
    /// Omitted when the cluster has no model label — never fabricate from the human label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mock_label: Option<Label>,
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

/// Load gold items from an explicit path (no process-env mutation).
pub fn load_gold_from_path(path: &std::path::Path) -> Result<Vec<GoldItem>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    load_jsonl(&text)
}

/// Load gold items from `SUITRUN_GOLD_PATH` when set, else `fallback` text.
pub fn load_gold_or_fallback(fallback: &str) -> Result<Vec<GoldItem>, String> {
    if let Ok(path) = std::env::var(GOLD_PATH_ENV) {
        return load_gold_from_path(std::path::Path::new(&path));
    }
    load_jsonl(fallback)
}

/// Parse `since` as RFC3339 or date-only `YYYY-MM-DD` (start of UTC day).
pub fn parse_since(raw: &str) -> AppResult<DateTime<Utc>> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = d
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| AppError::BadRequest(format!("invalid since date: {s}")))?;
        return Ok(ndt.and_utc());
    }
    Err(AppError::BadRequest(format!(
        "since must be RFC3339 or YYYY-MM-DD, got {s:?}"
    )))
}

/// Validate/normalize `limit` query text: omit/empty → default; non-integer or
/// `<= 0` → structured 400; else clamp to [`EXPORT_LIMIT_MAX`].
pub fn resolve_export_limit(limit: Option<&str>) -> AppResult<i64> {
    let Some(raw) = limit.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(EXPORT_LIMIT_DEFAULT);
    };
    let n: i64 = raw.parse().map_err(|_| {
        AppError::BadRequest(format!("limit must be a positive integer, got {raw:?}"))
    })?;
    if n <= 0 {
        return Err(AppError::BadRequest(
            "limit must be a positive integer".into(),
        ));
    }
    Ok(n.min(EXPORT_LIMIT_MAX))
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
/// At most one line per cluster (latest human label).
pub async fn export_project_jsonl(
    pool: &PgPool,
    project_id: Uuid,
    since: Option<DateTime<Utc>>,
    limit: i64,
) -> AppResult<String> {
    let rows: Vec<ExportRow> = sqlx::query_as(
        r#"
        WITH latest_human AS (
          SELECT DISTINCT ON (h.cluster_id)
            h.id AS label_id,
            h.cluster_id,
            h.label AS human_label,
            COALESCE(h.rationale, '') AS rationale,
            h.created_at
          FROM cluster_labels h
          JOIN result_clusters c ON c.id = h.cluster_id
          WHERE c.project_id = $1
            AND h.source = 'human'
            AND ($2::timestamptz IS NULL OR h.created_at >= $2)
          ORDER BY h.cluster_id, h.created_at DESC, h.id DESC
        )
        SELECT
          lh.label_id,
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
          lh.human_label,
          lh.rationale,
          (
            SELECT m.label
            FROM cluster_labels m
            WHERE m.cluster_id = c.id AND m.source = 'model'
            ORDER BY m.created_at DESC, m.id DESC
            LIMIT 1
          ) AS model_label
        FROM latest_human lh
        JOIN result_clusters c ON c.id = lh.cluster_id
        ORDER BY lh.created_at DESC, lh.label_id DESC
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
            mock_label: row.model_label,
            notes,
        };
        let line = serde_json::to_string(&item)
            .map_err(|e| AppError::Anyhow(anyhow::anyhow!("gold serialize: {e}")))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn load_gold_from_path_round_trips() {
        let path =
            std::env::temp_dir().join(format!("suitrun-gold-unit-{}.jsonl", std::process::id()));
        std::fs::write(
            &path,
            r#"{"id":"1","cluster_key":"k","raw_failure":{"type":"E","message":"m"},"label":"flaky","mock_label":"flaky"}
"#,
        )
        .unwrap();
        let items = load_gold_from_path(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].mock_label, Some(Label::Flaky));
    }

    #[test]
    fn parse_since_rfc3339_and_date() {
        let dt = parse_since("2020-01-02T03:04:05Z").unwrap();
        assert_eq!(dt.to_rfc3339(), "2020-01-02T03:04:05+00:00");
        let day = parse_since("2020-01-02").unwrap();
        assert_eq!(day.to_rfc3339(), "2020-01-02T00:00:00+00:00");
        assert!(parse_since("nope").is_err());
    }

    #[test]
    fn resolve_export_limit_rejects_non_positive_and_non_integer() {
        assert_eq!(resolve_export_limit(None).unwrap(), EXPORT_LIMIT_DEFAULT);
        assert_eq!(resolve_export_limit(Some("9")).unwrap(), 9);
        assert_eq!(
            resolve_export_limit(Some("999999")).unwrap(),
            EXPORT_LIMIT_MAX
        );
        assert!(resolve_export_limit(Some("0")).is_err());
        assert!(resolve_export_limit(Some("-1")).is_err());
        assert!(resolve_export_limit(Some("abc")).is_err());
    }
}
