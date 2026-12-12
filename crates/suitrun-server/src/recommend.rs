//! Shadow-mode PR test selection: rank cases for a changed-file list.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::api::{projects, runs};
use crate::embeddings;
use crate::error::{AppError, AppResult};
use crate::jobs;
use crate::state::AppState;
use crate::triage;

/// Cap on semantic score contribution (cosine similarity × this, rounded).
pub const SEMANTIC_SCORE_CAP: usize = 15;
/// Minimum cosine similarity (1 − distance) to emit a `semantic` reason.
pub const SEMANTIC_MIN_SIM: f64 = 0.35;
/// Max `diff_summary` characters kept after trim (excess is truncated).
pub const DIFF_SUMMARY_MAX_CHARS: usize = 2_000;
/// HNSW candidate pool size for the semantic distance query.
const SEMANTIC_CANDIDATE_LIMIT: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    PathToken,
    RequirementLink,
    FailureHistory,
    Semantic,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, ToSchema)]
pub struct CaseRef {
    pub case_id: Uuid,
    pub external_key: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Recommendation {
    #[serde(flatten)]
    pub case: CaseRef,
    pub score: usize,
    pub reasons: Vec<ReasonCode>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Recall {
    pub hit: usize,
    pub total: usize,
    pub missed: Vec<CaseRef>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RecommendResult {
    pub recommendations: Vec<Recommendation>,
    pub risk_notes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall: Option<Recall>,
    /// Token-only recall (no `semantic` reason) for the same `run_id` when AI is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall_token_only: Option<Recall>,
}

fn tokens(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_owned)
        .collect()
}

fn score_from_similarity(sim: f64, cap: usize, min_sim: f64) -> Option<usize> {
    if sim < min_sim {
        return None;
    }
    Some(((sim * cap as f64).round() as usize).max(1))
}

fn semantic_points(distance: f64) -> Option<usize> {
    let sim = (1.0 - distance).clamp(0.0, 1.0);
    score_from_similarity(sim, SEMANTIC_SCORE_CAP, SEMANTIC_MIN_SIM)
}

/// Redact + truncate optional diff summary for embedding (never fingerprint-normalize).
pub(crate) fn prepare_diff_summary(diff_summary: Option<&str>) -> Option<String> {
    let s = diff_summary.map(str::trim).filter(|s| !s.is_empty())?;
    let truncated: String = s.chars().take(DIFF_SUMMARY_MAX_CHARS).collect();
    let redacted = triage::redact_text(&truncated);
    if redacted.trim().is_empty() {
        None
    } else {
        Some(redacted)
    }
}

/// Build embedding query text. File paths are redacted only (not `normalize_text`,
/// which collapses multi-segment paths to `<PATH>/file`).
pub(crate) fn query_embed_text(changed_files: &[String], diff_summary: Option<&str>) -> String {
    let mut parts: Vec<String> = changed_files
        .iter()
        .map(|f| triage::redact_text(f.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(s) = prepare_diff_summary(diff_summary) {
        parts.push(s);
    }
    parts.join("\n")
}

fn recall_against(failed: &[CaseRef], recommended: &HashSet<Uuid>) -> Recall {
    let (hit, missed): (Vec<_>, Vec<_>) = failed
        .iter()
        .cloned()
        .partition(|c| recommended.contains(&c.case_id));
    Recall {
        hit: hit.len(),
        total: hit.len() + missed.len(),
        missed,
    }
}

/// Project-scoped HNSW neighbors. Uses `iterative_scan` + raised `ef_search` so a
/// `WHERE project_id = …` filter applied after the index scan still fills `LIMIT`
/// in multi-project databases (pgvector default `ef_search=40` is global).
pub(crate) async fn nearest_case_distances(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    query_vec: pgvector::Vector,
) -> Result<Vec<(Uuid, f64)>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // pgvector ≥0.8: keep scanning until LIMIT is filled after the project filter.
    // Older builds reject the GUC — use a savepoint so the transaction stays usable.
    sqlx::query("SAVEPOINT hnsw_iterative_scan")
        .execute(&mut *tx)
        .await?;
    if sqlx::query("SET LOCAL hnsw.iterative_scan = relaxed_order")
        .execute(&mut *tx)
        .await
        .is_err()
    {
        sqlx::query("ROLLBACK TO SAVEPOINT hnsw_iterative_scan")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("SET LOCAL hnsw.ef_search = 100")
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query_as::<_, (Uuid, f64)>(
        r#"
        SELECT c.id, (c.embedding <=> $1)::float8 AS distance
        FROM cases c
        WHERE c.project_id = $2 AND c.embedding IS NOT NULL
        ORDER BY c.embedding <=> $1
        LIMIT $3
        "#,
    )
    .bind(query_vec)
    .bind(project_id)
    .bind(SEMANTIC_CANDIDATE_LIMIT)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Rank cases for `changed_files`. When `before_run` is set, failure history from that
/// run onward is excluded, and the response includes shadow recall against that run.
/// With AI on, optional `diff_summary` feeds the semantic embedding query.
pub async fn recommend(
    state: &AppState,
    project_id: Uuid,
    changed_files: &[String],
    before_run: Option<Uuid>,
    diff_summary: Option<&str>,
) -> AppResult<RecommendResult> {
    if changed_files.is_empty() {
        return Err(AppError::BadRequest(
            "changed_files must be non-empty".into(),
        ));
    }
    projects::load_project(state, project_id).await?;

    let before_at = if let Some(run_id) = before_run {
        let run = runs::run_get(state, run_id).await?;
        if run.project_id != project_id {
            return Err(AppError::BadRequest(
                "run_id does not belong to project".into(),
            ));
        }
        Some(run.created_at)
    } else {
        None
    };

    let cases: Vec<CaseRef> = sqlx::query_as(
        "SELECT id AS case_id, external_key, title FROM cases WHERE project_id = $1 ORDER BY external_key",
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;

    let req_rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"
        SELECT rc.case_id, r.external_key, r.title
        FROM requirement_cases rc
        JOIN requirements r ON r.id = rc.requirement_id
        WHERE r.project_id = $1
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;

    // Failures counted via tests.latest_status (same source as shadow recall).
    let fail_rows: Vec<(Uuid, i64)> = sqlx::query_as(
        r#"
        SELECT t.case_id, LEAST(count(*), 10)::bigint
        FROM tests t
        JOIN runs rn ON rn.id = t.run_id
        WHERE rn.project_id = $1
          AND t.latest_status = 'failed'
          AND ($2::timestamptz IS NULL OR rn.created_at < $2)
        GROUP BY t.case_id
        "#,
    )
    .bind(project_id)
    .bind(before_at)
    .fetch_all(&state.db)
    .await?;
    let fail_map: HashMap<Uuid, usize> = fail_rows
        .into_iter()
        .map(|(id, n)| (id, n as usize))
        .collect();

    let file_tokens: Vec<HashSet<String>> = changed_files.iter().map(|f| tokens(f)).collect();
    let all_file_tokens: HashSet<String> = file_tokens.iter().flatten().cloned().collect();

    let mut req_boost: HashSet<Uuid> = HashSet::new();
    for (case_id, key, title) in &req_rows {
        let rt: HashSet<_> = tokens(key).union(&tokens(title)).cloned().collect();
        if rt.intersection(&all_file_tokens).next().is_some() {
            req_boost.insert(*case_id);
        }
    }

    // Semantic distances (AI on only). Embed failures fall back to token-only ranking.
    let mut semantic: HashMap<Uuid, usize> = HashMap::new();
    if state.config.ai.enabled {
        if let Err(e) =
            jobs::enqueue_case_embed_backfill(&state.db, &state.config.ai, project_id, None).await
        {
            tracing::warn!(%project_id, error = %e, "enqueue case_embed_backfill failed");
        }
        let q = query_embed_text(changed_files, diff_summary);
        if !q.is_empty() {
            match embeddings::embed_text(&state.http, &state.config.ai, &q).await {
                Ok(query_vec) => {
                    match nearest_case_distances(&state.db, project_id, query_vec).await {
                        Ok(rows) => {
                            for (id, distance) in rows {
                                if let Some(pts) = semantic_points(distance) {
                                    semantic.insert(id, pts);
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(%project_id, error = %e, "semantic distance query failed")
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(%project_id, error = %e, "recommend query embed failed; token-only")
                }
            }
        }
    }

    let mut scored = Vec::new();
    let mut token_only_ids: HashSet<Uuid> = HashSet::new();
    let mut covered = vec![false; changed_files.len()];

    for c in cases {
        let case_tok: HashSet<_> = tokens(&c.external_key)
            .union(&tokens(&c.title))
            .cloned()
            .collect();
        let mut reasons = Vec::new();
        let mut score = 0usize;
        let mut token_qualified = false;

        let path_hits = all_file_tokens.intersection(&case_tok).count();
        if path_hits > 0 {
            reasons.push(ReasonCode::PathToken);
            score += 10 + path_hits;
            token_qualified = true;
            for (i, ft) in file_tokens.iter().enumerate() {
                if ft.intersection(&case_tok).next().is_some() {
                    covered[i] = true;
                }
            }
        }

        if req_boost.contains(&c.case_id) {
            reasons.push(ReasonCode::RequirementLink);
            score += 5;
            token_qualified = true;
        }

        if let Some(&pts) = semantic.get(&c.case_id) {
            reasons.push(ReasonCode::Semantic);
            score += pts;
        }

        // Failure history applies to any recommended case (token and/or semantic).
        if !reasons.is_empty() {
            if let Some(&n) = fail_map.get(&c.case_id) {
                reasons.push(ReasonCode::FailureHistory);
                score += n;
            }
        }

        if token_qualified {
            token_only_ids.insert(c.case_id);
        }

        if reasons.is_empty() {
            continue;
        }

        scored.push(Recommendation {
            case: c,
            score,
            reasons,
        });
    }

    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.case.external_key.cmp(&b.case.external_key))
    });

    // Risk notes track path-token coverage of changed files only. Semantic hits
    // do not clear "no coverage" notes (path still uncovered by tokens).
    let mut risk_notes = Vec::new();
    let mut seen = HashSet::new();
    for (i, file) in changed_files.iter().enumerate() {
        if covered[i] {
            continue;
        }
        let note = match file.rsplit_once('/') {
            Some((dir, _)) if !dir.is_empty() => format!("no coverage for {dir}/**"),
            _ => format!("no coverage for {file}"),
        };
        if seen.insert(note.clone()) {
            risk_notes.push(note);
        }
    }

    let (recall, recall_token_only) = if let Some(run_id) = before_run {
        let failed: Vec<CaseRef> = sqlx::query_as(
            r#"
            SELECT DISTINCT c.id AS case_id, c.external_key, c.title
            FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND t.latest_status = 'failed'
            ORDER BY c.external_key
            "#,
        )
        .bind(run_id)
        .fetch_all(&state.db)
        .await?;
        let recommended: HashSet<Uuid> = scored.iter().map(|r| r.case.case_id).collect();
        let full = Some(recall_against(&failed, &recommended));
        let token_only = if state.config.ai.enabled {
            Some(recall_against(&failed, &token_only_ids))
        } else {
            None
        };
        (full, token_only)
    } else {
        (None, None)
    };

    Ok(RecommendResult {
        recommendations: scored,
        risk_notes,
        recall,
        recall_token_only,
    })
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn tokens_split_paths() {
        let t = tokens("src/auth/LoginPage.tsx");
        assert!(t.contains("auth"));
        assert!(t.contains("loginpage"));
    }

    #[test]
    fn tokens_preserve_deep_path_segments() {
        let path = "apps/web/src/pages/checkout/PaymentForm.tsx";
        let t = tokens(path);
        assert!(t.contains("checkout"), "{t:?}");
        assert!(t.contains("paymentform"), "{t:?}");
        assert!(t.contains("pages"), "{t:?}");
    }

    #[test]
    fn query_embed_text_keeps_deep_paths() {
        let path = "apps/web/src/pages/checkout/PaymentForm.tsx".to_string();
        let q = query_embed_text(
            std::slice::from_ref(&path),
            Some("Authorization: Bearer secret-token"),
        );
        assert!(
            q.contains("checkout/PaymentForm.tsx") || q.contains(&path),
            "path segments must survive: {q}"
        );
        assert!(!q.contains("<PATH>"), "must not fingerprint-normalize: {q}");
        assert!(q.contains("[REDACTED]"), "secrets must redact: {q}");
        assert!(!q.contains("secret-token"), "{q}");
    }

    #[test]
    fn prepare_diff_summary_caps_and_redacts() {
        let long: String = "a".repeat(DIFF_SUMMARY_MAX_CHARS + 50);
        let out = prepare_diff_summary(Some(&long)).unwrap();
        assert_eq!(out.chars().count(), DIFF_SUMMARY_MAX_CHARS);
        let secret = prepare_diff_summary(Some("TOKEN=shh do work")).unwrap();
        assert!(secret.contains("[REDACTED]"), "{secret}");
        assert!(!secret.contains("shh"), "{secret}");
    }

    #[test]
    fn semantic_points_threshold_floor_and_cap() {
        assert!(semantic_points(0.8).is_none()); // sim 0.2 < 0.35
        assert_eq!(semantic_points(1.0 - SEMANTIC_MIN_SIM), Some(5)); // 0.35*15 → 5
                                                                      // .max(1) floor: tiny similarity that rounds to 0 without the floor.
        assert_eq!(score_from_similarity(0.01, 15, 0.0), Some(1));
        // Cap is the literal 15 (not only the named constant).
        assert_eq!(semantic_points(0.0), Some(15));
        assert_eq!(semantic_points(0.5), Some(8));
    }
}
