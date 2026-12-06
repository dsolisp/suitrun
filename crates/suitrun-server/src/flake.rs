//! Flake-rate v1 (no LLM). Data only — never changes a result status.
//!
//! Signals:
//! - **Strong:** the same case both passed and failed on the same `commit_sha`
//!   (and the same `env` when both rows have one).
//! - **Window:** pass/fail mix over a sliding window. Default 30 days; widen to
//!   90 then 365 only when the narrower window has no results. The window used
//!   is reported.
//! - **Consistently failing:** only failures in the window. Not a flake.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// Ordered window sizes (days) tried until one has history.
pub const FLAKE_WINDOWS_DAYS: &[i64] = &[30, 90, 365];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlakeStats {
    pub is_flaky_candidate: bool,
    pub consistently_failing: bool,
    pub strong_signal: bool,
    pub window_days: Option<i64>,
    pub pass_count: i64,
    pub fail_count: i64,
    pub total_count: i64,
    /// `fail_count / (pass_count + fail_count)` when both sides are present.
    pub flake_rate: Option<f64>,
    pub same_commit_pass_fail: bool,
    pub insufficient_data: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

impl FlakeStats {
    pub fn insufficient() -> Self {
        Self {
            is_flaky_candidate: false,
            consistently_failing: false,
            strong_signal: false,
            window_days: None,
            pass_count: 0,
            fail_count: 0,
            total_count: 0,
            flake_rate: None,
            same_commit_pass_fail: false,
            insufficient_data: true,
            env: None,
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Default::default()))
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct HistoryRow {
    status: String,
    commit_sha: Option<String>,
    env: Option<String>,
    created_at: DateTime<Utc>,
}

/// Compute flake stats for one case in a project.
pub async fn flake_for_case(
    pool: &PgPool,
    project_id: Uuid,
    case_id: Uuid,
    env_filter: Option<&str>,
    now: DateTime<Utc>,
) -> Result<FlakeStats, sqlx::Error> {
    let rows: Vec<HistoryRow> = sqlx::query_as(
        r#"
        SELECT r.status, r.commit_sha, r.env, r.created_at
        FROM results r
        JOIN tests t ON t.id = r.test_id
        JOIN runs run ON run.id = t.run_id
        WHERE run.project_id = $1
          AND t.case_id = $2
          AND r.status IN ('passed', 'failed')
          AND ($3::text IS NULL OR r.env IS NULL OR r.env = $3)
        ORDER BY r.created_at DESC
        LIMIT 5000
        "#,
    )
    .bind(project_id)
    .bind(case_id)
    .bind(env_filter)
    .fetch_all(pool)
    .await?;

    Ok(compute_flake_stats(&rows, env_filter, now))
}

/// Pure flake math over an already-loaded history.
pub(crate) fn compute_flake_stats(
    rows: &[HistoryRow],
    env_filter: Option<&str>,
    now: DateTime<Utc>,
) -> FlakeStats {
    if rows.is_empty() {
        let mut stats = FlakeStats::insufficient();
        stats.env = env_filter.map(str::to_string);
        return stats;
    }

    let strong = same_commit_pass_fail(rows);

    // Find the first window with any pass/fail rows.
    for &days in FLAKE_WINDOWS_DAYS {
        let start = now - Duration::days(days);
        let window_rows: Vec<&HistoryRow> =
            rows.iter().filter(|r| r.created_at >= start).collect();
        if !window_rows.is_empty() {
            return finalize(strong, days, &window_rows, env_filter);
        }
    }

    // All rows are older than the widest window: still report them under it.
    let all: Vec<&HistoryRow> = rows.iter().collect();
    let days = *FLAKE_WINDOWS_DAYS.last().unwrap_or(&365);
    finalize(strong, days, &all, env_filter)
}

fn finalize(
    strong: bool,
    window_days: i64,
    rows: &[&HistoryRow],
    env_filter: Option<&str>,
) -> FlakeStats {
    let pass_count = rows.iter().filter(|r| r.status == "passed").count() as i64;
    let fail_count = rows.iter().filter(|r| r.status == "failed").count() as i64;
    let total_count = pass_count + fail_count;

    let consistently_failing = total_count > 0 && pass_count == 0 && fail_count > 0;
    let mixed = pass_count > 0 && fail_count > 0;
    let is_flaky_candidate = (strong || mixed) && !consistently_failing;
    let flake_rate = if mixed {
        Some((fail_count as f64) / (total_count as f64))
    } else {
        None
    };

    FlakeStats {
        is_flaky_candidate,
        consistently_failing,
        strong_signal: strong,
        window_days: Some(window_days),
        pass_count,
        fail_count,
        total_count,
        flake_rate,
        same_commit_pass_fail: strong,
        insufficient_data: total_count == 0,
        env: env_filter.map(str::to_string),
    }
}

fn same_commit_pass_fail(rows: &[HistoryRow]) -> bool {
    use std::collections::HashMap;
    #[derive(Default)]
    struct Acc {
        passed: bool,
        failed: bool,
    }
    let mut by_key: HashMap<(String, Option<String>), Acc> = HashMap::new();
    for row in rows {
        let Some(commit) = row.commit_sha.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty())
        else {
            continue;
        };
        // When either side lacks env, still compare on commit alone (key env=None).
        // When both have env, also track the env-scoped bucket.
        let commit_key = (commit.to_string(), None);
        let entry = by_key.entry(commit_key).or_default();
        if row.status == "passed" {
            entry.passed = true;
        } else if row.status == "failed" {
            entry.failed = true;
        }
        if let Some(env) = row.env.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let env_key = (commit.to_string(), Some(env.to_string()));
            let entry = by_key.entry(env_key).or_default();
            if row.status == "passed" {
                entry.passed = true;
            } else if row.status == "failed" {
                entry.failed = true;
            }
        }
    }
    by_key.values().any(|acc| acc.passed && acc.failed)
}

/// Merge per-member flake stats into one cluster-level summary.
pub fn merge_cluster_flake(members: &[FlakeStats]) -> FlakeStats {
    if members.is_empty() {
        return FlakeStats::insufficient();
    }
    let strong = members.iter().any(|m| m.strong_signal);
    let any_flaky = members.iter().any(|m| m.is_flaky_candidate);
    let all_consistent = members.iter().all(|m| m.consistently_failing);
    let pass_count = members.iter().map(|m| m.pass_count).sum();
    let fail_count = members.iter().map(|m| m.fail_count).sum();
    let total_count = pass_count + fail_count;
    let window_days = members.iter().filter_map(|m| m.window_days).min();
    let mixed = pass_count > 0 && fail_count > 0;
    let flake_rate = if mixed {
        Some((fail_count as f64) / (total_count as f64))
    } else {
        None
    };
    FlakeStats {
        is_flaky_candidate: any_flaky || (strong && !all_consistent),
        consistently_failing: all_consistent && !any_flaky && !strong,
        strong_signal: strong,
        window_days,
        pass_count,
        fail_count,
        total_count,
        flake_rate,
        same_commit_pass_fail: strong,
        insufficient_data: members.iter().all(|m| m.insufficient_data),
        env: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str, commit: Option<&str>, days_ago: i64) -> HistoryRow {
        HistoryRow {
            status: status.into(),
            commit_sha: commit.map(str::to_string),
            env: None,
            created_at: Utc::now() - Duration::days(days_ago),
        }
    }

    #[test]
    fn pass_and_fail_same_commit_is_flake_candidate() {
        let now = Utc::now();
        let rows = vec![
            row("passed", Some("abc"), 1),
            row("failed", Some("abc"), 2),
        ];
        let stats = compute_flake_stats(&rows, None, now);
        assert!(stats.strong_signal);
        assert!(stats.same_commit_pass_fail);
        assert!(stats.is_flaky_candidate);
        assert!(!stats.consistently_failing);
        assert_eq!(stats.window_days, Some(30));
    }

    #[test]
    fn always_failing_is_consistently_failing_not_flaky() {
        let now = Utc::now();
        let rows = vec![
            row("failed", Some("c1"), 1),
            row("failed", Some("c2"), 2),
            row("failed", Some("c3"), 3),
        ];
        let stats = compute_flake_stats(&rows, None, now);
        assert!(stats.consistently_failing);
        assert!(!stats.is_flaky_candidate);
        assert!(!stats.strong_signal);
        assert_eq!(stats.fail_count, 3);
        assert_eq!(stats.pass_count, 0);
    }

    #[test]
    fn window_widens_when_recent_history_empty() {
        let now = Utc::now();
        let rows = vec![
            row("passed", Some("x"), 40),
            row("failed", Some("y"), 45),
        ];
        let stats = compute_flake_stats(&rows, None, now);
        assert_eq!(stats.window_days, Some(90));
        assert!(stats.is_flaky_candidate);
    }

    #[test]
    fn empty_history_is_insufficient() {
        let stats = compute_flake_stats(&[], None, Utc::now());
        assert!(stats.insufficient_data);
        assert!(!stats.is_flaky_candidate);
    }
}
