//! Markdown / text rendering for run summary and compare (used by the Action comment).

use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct RunReportSummary {
    #[allow(dead_code)]
    pub run_id: Uuid,
    pub total: i64,
    pub by_status: Value,
}

#[derive(Debug, Deserialize)]
pub struct RunCompare {
    pub head_run_id: Uuid,
    pub base_run_id: Uuid,
    pub items: Vec<RunCompareItem>,
    pub total: i64,
}

#[derive(Debug, Deserialize)]
pub struct RunCompareItem {
    pub bucket: String,
    #[allow(dead_code)]
    pub case_id: Uuid,
    pub external_key: String,
    #[allow(dead_code)]
    pub title: String,
    pub head_status: Option<String>,
    pub base_status: Option<String>,
    pub flaky_or_quarantined: bool,
}

#[derive(Debug, Deserialize)]
pub struct ClusterPage {
    pub items: Vec<ClusterBrief>,
}

#[derive(Debug, Deserialize)]
pub struct ClusterBrief {
    pub signature: String,
    pub size: i32,
    pub effective_label: Option<String>,
    #[allow(dead_code)]
    pub representative_text: String,
}

fn status_count(by_status: &Value, key: &str) -> i64 {
    by_status
        .get(key)
        .and_then(|v| v.as_i64())
        .or_else(|| {
            by_status
                .get(key)
                .and_then(|v| v.as_u64().map(|n| n as i64))
        })
        .unwrap_or(0)
}

/// Sticky marker so the Action can find and update one comment.
pub const COMMENT_MARKER: &str = "<!-- suitrun-summary -->";

/// Render a short PR comment body (≤ ~20 lines of substance).
pub fn render_markdown(
    summary: &RunReportSummary,
    run_url: &str,
    compare: Option<&RunCompare>,
    clusters: &[ClusterBrief],
    triage_pending: bool,
) -> String {
    let passed = status_count(&summary.by_status, "passed");
    let failed = status_count(&summary.by_status, "failed");
    let quarantined = status_count(&summary.by_status, "quarantined");
    let mut lines = vec![
        COMMENT_MARKER.to_string(),
        "## Suitrun".to_string(),
        format!(
            "**{passed} passed · {failed} failed · {quarantined} quarantined** ({} total)",
            summary.total
        ),
        format!("[Open run]({run_url})"),
    ];

    if let Some(cmp) = compare {
        let newly: Vec<_> = cmp
            .items
            .iter()
            .filter(|i| i.bucket == "newly_failing")
            .collect();
        if newly.is_empty() {
            lines.push("### Newly failing".into());
            lines.push("_None vs base._".into());
        } else {
            lines.push(format!("### Newly failing ({})", newly.len()));
            for item in newly.iter().take(5) {
                let flag = if item.flaky_or_quarantined {
                    " _(flaky/quarantined)_"
                } else {
                    ""
                };
                lines.push(format!(
                    "- `{}` — {} (was {}){flag}",
                    item.external_key,
                    item.head_status.as_deref().unwrap_or("?"),
                    item.base_status.as_deref().unwrap_or("?")
                ));
            }
            if newly.len() > 5 {
                lines.push(format!("- …and {} more", newly.len() - 5));
            }
        }
    }

    if triage_pending {
        lines.push("### Clusters".into());
        lines.push("_Triage still running — clusters not ready._".into());
    } else if !clusters.is_empty() {
        lines.push("### Top clusters".into());
        for (i, c) in clusters.iter().take(5).enumerate() {
            let label = c.effective_label.as_deref().unwrap_or("unlabeled");
            let sig = truncate(&c.signature, 60);
            lines.push(format!("{}. **{label}** ({}) — `{sig}`", i + 1, c.size));
        }
    }

    lines.join("\n")
}

pub fn render_compare_text(cmp: &RunCompare) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "compare head={} base={} total_diffs={}\n",
        cmp.head_run_id, cmp.base_run_id, cmp.total
    ));
    for bucket in [
        "newly_failing",
        "fixed",
        "still_failing",
        "only_in_head",
        "only_in_base",
    ] {
        let rows: Vec<_> = cmp.items.iter().filter(|i| i.bucket == bucket).collect();
        out.push_str(&format!("\n[{bucket}] ({})\n", rows.len()));
        for r in rows {
            let flag = if r.flaky_or_quarantined { " *" } else { "" };
            out.push_str(&format!(
                "  {}  head={} base={}{flag}\n",
                r.external_key,
                r.head_status.as_deref().unwrap_or("-"),
                r.base_status.as_deref().unwrap_or("-"),
            ));
        }
    }
    out
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn summary(passed: i64, failed: i64, quarantined: i64) -> RunReportSummary {
        RunReportSummary {
            run_id: Uuid::nil(),
            total: passed + failed + quarantined,
            by_status: json!({
                "passed": passed,
                "failed": failed,
                "quarantined": quarantined,
            }),
        }
    }

    #[test]
    fn markdown_passing_run() {
        let md = render_markdown(&summary(10, 0, 0), "https://app/runs/1", None, &[], false);
        assert!(md.contains(COMMENT_MARKER));
        assert!(md.contains("10 passed · 0 failed · 0 quarantined"));
        assert!(md.contains("[Open run](https://app/runs/1)"));
        assert!(!md.contains("### Clusters"));
        assert!(!md.contains("Newly failing"));
    }

    #[test]
    fn markdown_failing_with_clusters() {
        let clusters = vec![ClusterBrief {
            signature: "AssertionError: boom".into(),
            size: 3,
            effective_label: Some("product_bug".into()),
            representative_text: "boom".into(),
        }];
        let md = render_markdown(
            &summary(8, 3, 0),
            "https://app/runs/2",
            None,
            &clusters,
            false,
        );
        assert!(md.contains("8 passed · 3 failed · 0 quarantined"));
        assert!(md.contains("### Top clusters"));
        assert!(md.contains("**product_bug** (3)"));
        assert!(md.contains("AssertionError: boom"));
    }

    #[test]
    fn markdown_quarantine_and_compare() {
        let cmp = RunCompare {
            head_run_id: Uuid::nil(),
            base_run_id: Uuid::from_u128(1),
            total: 1,
            items: vec![RunCompareItem {
                bucket: "newly_failing".into(),
                case_id: Uuid::nil(),
                external_key: "login.spec".into(),
                title: "login".into(),
                head_status: Some("quarantined".into()),
                base_status: Some("passed".into()),
                flaky_or_quarantined: true,
            }],
        };
        let md = render_markdown(
            &summary(5, 0, 1),
            "https://app/runs/3",
            Some(&cmp),
            &[],
            false,
        );
        assert!(md.contains("5 passed · 0 failed · 1 quarantined"));
        assert!(md.contains("### Newly failing (1)"));
        assert!(md.contains("`login.spec` — quarantined (was passed) _(flaky/quarantined)_"));
    }

    #[test]
    fn markdown_triage_pending() {
        let md = render_markdown(&summary(1, 1, 0), "https://app/runs/4", None, &[], true);
        assert!(md.contains("_Triage still running — clusters not ready._"));
        assert!(!md.contains("### Top clusters"));
    }
}
