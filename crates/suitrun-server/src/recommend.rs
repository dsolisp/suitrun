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
const SEMANTIC_SCORE_CAP: usize = 15;
/// Minimum cosine similarity (1 − distance) to emit a `semantic` reason.
const SEMANTIC_MIN_SIM: f64 = 0.35;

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

fn semantic_points(distance: f64) -> Option<usize> {
    let sim = (1.0 - distance).clamp(0.0, 1.0);
    if sim < SEMANTIC_MIN_SIM {
        return None;
    }
    Some(((sim * SEMANTIC_SCORE_CAP as f64).round() as usize).max(1))
}

fn query_embed_text(changed_files: &[String], diff_summary: Option<&str>) -> String {
    let mut parts: Vec<&str> = changed_files.iter().map(String::as_str).collect();
    if let Some(s) = diff_summary.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(s);
    }
    triage::normalize_text(&parts.join("\n"))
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

    // Semantic distances (AI on only). Failures fall back to token-only ranking.
    let mut semantic: HashMap<Uuid, usize> = HashMap::new();
    if state.config.ai.enabled {
        let _ = jobs::enqueue_case_embed_backfill(&state.db, &state.config.ai, project_id).await;
        let q = query_embed_text(changed_files, diff_summary);
        if !q.is_empty() {
            if let Ok(query_vec) = embeddings::embed_text(&state.http, &state.config.ai, &q).await {
                if let Ok(rows) = sqlx::query_as::<_, (Uuid, f64)>(
                    r#"
                    SELECT c.id, (c.embedding <=> $1)::float8 AS distance
                    FROM cases c
                    WHERE c.project_id = $2 AND c.embedding IS NOT NULL
                    "#,
                )
                .bind(query_vec)
                .bind(project_id)
                .fetch_all(&state.db)
                .await
                {
                    for (id, distance) in rows {
                        if let Some(pts) = semantic_points(distance) {
                            semantic.insert(id, pts);
                        }
                    }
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

        if token_qualified {
            if let Some(&n) = fail_map.get(&c.case_id) {
                reasons.push(ReasonCode::FailureHistory);
                score += n;
            }
            token_only_ids.insert(c.case_id);
        }

        if let Some(&pts) = semantic.get(&c.case_id) {
            reasons.push(ReasonCode::Semantic);
            score += pts;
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
    fn semantic_points_threshold_and_cap() {
        assert!(semantic_points(0.8).is_none());
        assert_eq!(semantic_points(0.0), Some(SEMANTIC_SCORE_CAP));
        assert_eq!(semantic_points(0.5), Some(8));
    }
}
