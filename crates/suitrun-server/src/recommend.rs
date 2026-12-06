//! Shadow-mode PR test selection: rank cases for a changed-file list.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::api::{projects, runs};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    PathToken,
    RequirementLink,
    FailureHistory,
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
}

#[derive(Debug, sqlx::FromRow)]
struct FailCount {
    case_id: Uuid,
    n: i64,
}

fn tokens(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_owned)
        .collect()
}

/// Rank cases for `changed_files`. When `before_run` is set, failure history from that
/// run onward is excluded, and the response includes shadow recall against that run.
pub async fn recommend(
    state: &AppState,
    project_id: Uuid,
    changed_files: &[String],
    before_run: Option<Uuid>,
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
    let fail_rows: Vec<FailCount> = sqlx::query_as(
        r#"
        SELECT t.case_id, count(*)::bigint AS n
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
        .map(|r| (r.case_id, usize::try_from(r.n).unwrap_or(usize::MAX)))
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

    let mut scored = Vec::new();
    let mut covered = vec![false; changed_files.len()];

    for c in cases {
        let case_tok: HashSet<_> = tokens(&c.external_key)
            .union(&tokens(&c.title))
            .cloned()
            .collect();
        let mut reasons = Vec::new();
        let mut score = 0usize;

        let path_hits = all_file_tokens.intersection(&case_tok).count();
        if path_hits > 0 {
            reasons.push(ReasonCode::PathToken);
            score += 10 + path_hits;
            for (i, ft) in file_tokens.iter().enumerate() {
                if ft.intersection(&case_tok).next().is_some() {
                    covered[i] = true;
                }
            }
        }

        if req_boost.contains(&c.case_id) {
            reasons.push(ReasonCode::RequirementLink);
            score += 5;
        }

        if reasons.is_empty() {
            continue;
        }

        if let Some(&n) = fail_map.get(&c.case_id) {
            reasons.push(ReasonCode::FailureHistory);
            score += n.min(10);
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
    let mut seen_dirs = HashSet::new();
    for (i, file) in changed_files.iter().enumerate() {
        if covered[i] {
            continue;
        }
        let note_path = file
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .filter(|d| !d.is_empty())
            .unwrap_or(file.as_str());
        if seen_dirs.insert(note_path.to_owned()) {
            risk_notes.push(format!("no coverage for {note_path}/**"));
        }
    }

    let recall = if let Some(run_id) = before_run {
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
        let (hit, missed): (Vec<_>, Vec<_>) = failed
            .into_iter()
            .partition(|c| recommended.contains(&c.case_id));
        Some(Recall {
            hit: hit.len(),
            total: hit.len() + missed.len(),
            missed,
        })
    } else {
        None
    };

    Ok(RecommendResult {
        recommendations: scored,
        risk_notes,
        recall,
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
}
