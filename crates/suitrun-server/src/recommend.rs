//! Shadow-mode PR test selection: rank cases for a changed-file list.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    PathToken,
    RequirementLink,
    FailureHistory,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Recommendation {
    pub case_id: Uuid,
    pub external_key: String,
    pub title: String,
    pub score: i32,
    pub reasons: Vec<ReasonCode>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MissedCase {
    pub case_id: Uuid,
    pub external_key: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Recall {
    /// Failed cases in the run that appear in recommendations.
    pub hit: i32,
    /// Failed cases in the run.
    pub total: i32,
    pub missed: Vec<MissedCase>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RecommendResult {
    pub recommendations: Vec<Recommendation>,
    pub risk_notes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall: Option<Recall>,
}

#[derive(Debug, sqlx::FromRow)]
struct CaseRow {
    id: Uuid,
    external_key: String,
    title: String,
}

#[derive(Debug, sqlx::FromRow)]
struct FailedRow {
    case_id: Uuid,
    external_key: String,
    title: String,
}

#[derive(Debug, sqlx::FromRow)]
struct FailCount {
    case_id: Uuid,
    n: i64,
}

/// Tokenize a path or label into lowercase alphanumeric segments (len ≥ 3).
pub fn tokens(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_owned)
        .collect()
}

/// Rank cases for `changed_files`. When `before_run` is set, failure history from that
/// run onward is excluded, and the response includes shadow recall against that run.
pub async fn recommend(
    db: &PgPool,
    project_id: Uuid,
    changed_files: &[String],
    before_run: Option<Uuid>,
) -> AppResult<RecommendResult> {
    if changed_files.is_empty() {
        return Err(AppError::BadRequest(
            "changed_files must be non-empty".into(),
        ));
    }

    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1)")
        .bind(project_id)
        .fetch_one(db)
        .await?;
    if !exists {
        return Err(AppError::NotFound);
    }

    let mut before_at = None;
    if let Some(run_id) = before_run {
        let row: Option<(Uuid, chrono::DateTime<chrono::Utc>)> =
            sqlx::query_as("SELECT project_id, created_at FROM runs WHERE id = $1")
                .bind(run_id)
                .fetch_optional(db)
                .await?;
        let Some((pid, created_at)) = row else {
            return Err(AppError::NotFound);
        };
        if pid != project_id {
            return Err(AppError::BadRequest(
                "run_id does not belong to project".into(),
            ));
        }
        before_at = Some(created_at);
    }

    let cases: Vec<CaseRow> = sqlx::query_as(
        "SELECT id, external_key, title FROM cases WHERE project_id = $1 ORDER BY external_key",
    )
    .bind(project_id)
    .fetch_all(db)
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
    .fetch_all(db)
    .await?;

    let fail_rows: Vec<FailCount> = if let Some(at) = before_at {
        sqlx::query_as(
            r#"
            SELECT t.case_id, count(*)::bigint AS n
            FROM results res
            JOIN tests t ON t.id = res.test_id
            JOIN runs rn ON rn.id = t.run_id
            WHERE rn.project_id = $1 AND res.status = 'failed' AND rn.created_at < $2
            GROUP BY t.case_id
            "#,
        )
        .bind(project_id)
        .bind(at)
        .fetch_all(db)
        .await?
    } else {
        sqlx::query_as(
            r#"
            SELECT t.case_id, count(*)::bigint AS n
            FROM results res
            JOIN tests t ON t.id = res.test_id
            JOIN runs rn ON rn.id = t.run_id
            WHERE rn.project_id = $1 AND res.status = 'failed'
            GROUP BY t.case_id
            "#,
        )
        .bind(project_id)
        .fetch_all(db)
        .await?
    };
    let fail_map: HashMap<Uuid, i64> = fail_rows.into_iter().map(|r| (r.case_id, r.n)).collect();

    let file_tokens: Vec<HashSet<String>> = changed_files.iter().map(|f| tokens(f)).collect();
    let all_file_tokens: HashSet<String> = file_tokens.iter().flatten().cloned().collect();

    let mut req_boost: HashSet<Uuid> = HashSet::new();
    for (case_id, key, title) in &req_rows {
        let rt: HashSet<String> = tokens(key).union(&tokens(title)).cloned().collect();
        if rt.intersection(&all_file_tokens).next().is_some() {
            req_boost.insert(*case_id);
        }
    }

    let mut scored: Vec<Recommendation> = Vec::new();
    let mut case_tokens: HashMap<Uuid, HashSet<String>> = HashMap::new();

    for c in &cases {
        let case_tok: HashSet<String> = tokens(&c.external_key)
            .union(&tokens(&c.title))
            .cloned()
            .collect();
        case_tokens.insert(c.id, case_tok.clone());

        let mut reasons = Vec::new();
        let mut score = 0i32;

        let path_hits = all_file_tokens.intersection(&case_tok).count();
        if path_hits > 0 {
            reasons.push(ReasonCode::PathToken);
            score += 10 + path_hits as i32;
        }

        if req_boost.contains(&c.id) {
            reasons.push(ReasonCode::RequirementLink);
            score += 5;
        }

        if reasons.is_empty() {
            continue;
        }

        if let Some(&n) = fail_map.get(&c.id) {
            if n > 0 {
                reasons.push(ReasonCode::FailureHistory);
                score += n.min(10) as i32;
            }
        }

        scored.push(Recommendation {
            case_id: c.id,
            external_key: c.external_key.clone(),
            title: c.title.clone(),
            score,
            reasons,
        });
    }

    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.external_key.cmp(&b.external_key))
    });

    let mut risk_notes = Vec::new();
    let mut seen_dirs = HashSet::new();
    for (i, file) in changed_files.iter().enumerate() {
        let covered = scored.iter().any(|r| {
            case_tokens
                .get(&r.case_id)
                .is_some_and(|ct| file_tokens[i].intersection(ct).next().is_some())
        });
        if covered {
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
        let failed: Vec<FailedRow> = sqlx::query_as(
            r#"
            SELECT DISTINCT c.id AS case_id, c.external_key, c.title
            FROM tests t
            JOIN cases c ON c.id = t.case_id
            WHERE t.run_id = $1 AND t.latest_status = 'failed'
            ORDER BY c.external_key
            "#,
        )
        .bind(run_id)
        .fetch_all(db)
        .await?;
        let recommended: HashSet<Uuid> = scored.iter().map(|r| r.case_id).collect();
        let hit = failed
            .iter()
            .filter(|f| recommended.contains(&f.case_id))
            .count();
        let missed: Vec<MissedCase> = failed
            .iter()
            .filter(|f| !recommended.contains(&f.case_id))
            .map(|f| MissedCase {
                case_id: f.case_id,
                external_key: f.external_key.clone(),
                title: f.title.clone(),
            })
            .collect();
        Some(Recall {
            hit: i32::try_from(hit).unwrap_or(i32::MAX),
            total: i32::try_from(failed.len()).unwrap_or(i32::MAX),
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
        assert!(t.contains("src"));
    }
}
