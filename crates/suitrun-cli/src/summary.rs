//! Markdown / text rendering for run summary and compare (used by the Action comment).

use serde_json::Value;
use suitrun_api_types::{ClusterBrief, RunCompare, RunCompareItem, RunReportSummary};

use crate::model::truncate_chars;

/// First line of every sticky PR comment; Action matches `startsWith` on bot comments.
pub const COMMENT_MARKER: &str = "<!-- suitrun-summary -->";

pub fn status_count(by_status: &Value, key: &str) -> i64 {
    by_status.get(key).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Blocking regressions: newly_failing and not flaky/quarantined.
pub fn has_blocking_new_failures(items: &[RunCompareItem]) -> bool {
    items
        .iter()
        .any(|i| i.bucket == "newly_failing" && !i.flaky_or_quarantined)
}

/// Whether `--fail-on-new-failures` should exit non-zero.
pub fn should_exit_fail_on_new_failures(flag: bool, items: &[RunCompareItem]) -> bool {
    flag && has_blocking_new_failures(items)
}

/// Keep paging compare results until `items_len` reaches `total`.
pub fn need_another_compare_page(items_len: usize, total: i64) -> bool {
    (items_len as i64) < total
}

pub fn advance_compare_offset(offset: i64, page_size: i64) -> i64 {
    offset + page_size
}

/// Cluster wait for markdown summary: skip when there are no failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterWaitPlan {
    Skip,
    /// `poll == false` means fetch once; `true` means poll up to wait budget.
    Probe {
        poll: bool,
    },
}

pub fn cluster_wait_plan(fail_count: i64, wait_clusters_secs: u64) -> ClusterWaitPlan {
    if fail_count <= 0 {
        ClusterWaitPlan::Skip
    } else {
        ClusterWaitPlan::Probe {
            poll: wait_clusters_secs > 0,
        }
    }
}

/// Open runs cannot have finished triage yet.
pub fn triage_pending_if_run_open(run_status: &str) -> bool {
    run_status != "closed"
}

/// Escape text for inline markdown (code spans / labels in PR comments).
/// Labels are also embedded inside `**...**`, so `*` / `_` / `#` / `\` / `[]` are neutralized.
pub fn md_inline(raw: &str) -> String {
    let flat: String = raw
        .chars()
        .map(|c| match c {
            '\n' | '\r' => ' ',
            c => c,
        })
        .collect();
    let flat = flat.trim();
    // Break autolinks / mentions and neutralize markdown / HTML-ish chars.
    let mut out = String::with_capacity(flat.len());
    for c in flat.chars() {
        match c {
            '`' => out.push('ˈ'),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '@' => out.push('﹫'),
            '|' => out.push_str("\\|"),
            '[' => out.push('［'),
            ']' => out.push('］'),
            '*' => out.push('∗'),
            '_' => out.push('＿'),
            '#' => out.push('＃'),
            '\\' => out.push('⧵'),
            other => out.push(other),
        }
    }
    out
}

const NEWLY_FAILING_DISPLAY_CAP: usize = 5;
const CLUSTER_DISPLAY_CAP: usize = 5;

/// Render a short PR comment body.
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
            for item in newly.iter().take(NEWLY_FAILING_DISPLAY_CAP) {
                let flag = if item.flaky_or_quarantined {
                    " _(flaky/quarantined)_"
                } else {
                    ""
                };
                lines.push(format!(
                    "- `{}` — {} (was {}){flag}",
                    md_inline(&item.external_key),
                    md_inline(item.head_status.as_deref().unwrap_or("?")),
                    md_inline(item.base_status.as_deref().unwrap_or("?"))
                ));
            }
            if newly.len() > NEWLY_FAILING_DISPLAY_CAP {
                lines.push(format!(
                    "- …and {} more",
                    newly.len() - NEWLY_FAILING_DISPLAY_CAP
                ));
            }
        }
    }

    if triage_pending {
        lines.push("### Clusters".into());
        lines.push("_Triage still running — clusters not ready._".into());
    } else if !clusters.is_empty() {
        lines.push("### Top clusters".into());
        for (i, c) in clusters.iter().take(CLUSTER_DISPLAY_CAP).enumerate() {
            let label = md_inline(c.effective_label.as_deref().unwrap_or("unlabeled"));
            let sig = truncate_chars(&md_inline(&c.signature), 60);
            lines.push(format!("{}. **{label}** ({}) — `{sig}`", i + 1, c.size));
        }
        if clusters.len() > CLUSTER_DISPLAY_CAP {
            lines.push(format!(
                "- …and {} more",
                clusters.len() - CLUSTER_DISPLAY_CAP
            ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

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

    fn item(bucket: &str, key: &str, flaky: bool) -> RunCompareItem {
        RunCompareItem {
            bucket: bucket.into(),
            case_id: Uuid::nil(),
            external_key: key.into(),
            title: key.into(),
            head_status: Some("failed".into()),
            base_status: Some("passed".into()),
            flaky_or_quarantined: flaky,
        }
    }

    #[test]
    fn markdown_passing_run() {
        let md = render_markdown(&summary(10, 0, 0), "https://app/runs/1", None, &[], false);
        assert!(md.starts_with(COMMENT_MARKER));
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
        assert!(md.contains("**product＿bug** (3)"), "{md}");
        assert!(md.contains("AssertionError: boom"));
    }

    #[test]
    fn markdown_quarantine_and_compare() {
        let cmp = RunCompare {
            head_run_id: Uuid::nil(),
            base_run_id: Uuid::from_u128(1),
            total: 1,
            limit: 200,
            offset: 0,
            items: vec![item("newly_failing", "login.spec", true)],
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
        assert!(md.contains("`login.spec` — failed (was passed) _(flaky/quarantined)_"));
    }

    #[test]
    fn markdown_triage_pending() {
        let md = render_markdown(&summary(1, 1, 0), "https://app/runs/4", None, &[], true);
        assert!(md.contains("_Triage still running — clusters not ready._"));
        assert!(!md.contains("### Top clusters"));
    }

    #[test]
    fn markdown_escapes_dangerous_inline() {
        let cmp = RunCompare {
            head_run_id: Uuid::nil(),
            base_run_id: Uuid::from_u128(1),
            total: 1,
            limit: 200,
            offset: 0,
            items: vec![RunCompareItem {
                bucket: "newly_failing".into(),
                case_id: Uuid::nil(),
                external_key: "a`b\n@user <script>|x[y]*_#\\z".into(),
                title: "t".into(),
                head_status: Some("failed".into()),
                base_status: Some("passed".into()),
                flaky_or_quarantined: true,
            }],
        };
        let clusters = [ClusterBrief {
            signature: "sig`@evil".into(),
            size: 1,
            effective_label: Some("lab`*el_#".into()),
        }];
        let md = render_markdown(
            &summary(0, 1, 0),
            "https://app/runs/5",
            Some(&cmp),
            &clusters,
            false,
        );
        assert!(
            md.contains(
                "- `aˈb ﹫user &lt;script&gt;\\|x［y］∗＿＃⧵z` — failed (was passed) _(flaky/quarantined)_"
            ),
            "{md}"
        );
        assert!(
            !md.contains("`aˈb\n"),
            "raw newline must not survive in key: {md}"
        );
        assert!(md.contains("**labˈ∗el＿＃**"), "{md}");
        assert!(md.contains("`sigˈ﹫evil`"), "{md}");
        let text = render_compare_text(&cmp);
        assert!(text.contains(" *"), "flaky marker in compare text: {text}");
    }

    #[test]
    fn compare_pagination_helpers() {
        assert!(need_another_compare_page(0, 1));
        assert!(need_another_compare_page(200, 400));
        assert!(!need_another_compare_page(400, 400));
        assert!(!need_another_compare_page(401, 400));
        assert_eq!(advance_compare_offset(0, 200), 200);
        assert_eq!(advance_compare_offset(200, 200), 400);
    }

    #[test]
    fn fail_on_new_failures_exit_respects_flag() {
        let blocking = [item("newly_failing", "a", false)];
        let flaky = [item("newly_failing", "a", true)];
        assert!(should_exit_fail_on_new_failures(true, &blocking));
        assert!(!should_exit_fail_on_new_failures(false, &blocking));
        assert!(!should_exit_fail_on_new_failures(true, &flaky));
        assert!(!should_exit_fail_on_new_failures(true, &[]));
    }

    #[test]
    fn cluster_wait_skips_zero_failures_and_flags_open_runs() {
        assert_eq!(cluster_wait_plan(0, 10), ClusterWaitPlan::Skip);
        assert_eq!(
            cluster_wait_plan(2, 0),
            ClusterWaitPlan::Probe { poll: false }
        );
        assert_eq!(
            cluster_wait_plan(2, 10),
            ClusterWaitPlan::Probe { poll: true }
        );
        assert!(triage_pending_if_run_open("open"));
        assert!(!triage_pending_if_run_open("closed"));
    }

    #[test]
    fn markdown_truncates_newly_failing_list() {
        let items: Vec<_> = (0..7)
            .map(|i| item("newly_failing", &format!("case-{i}"), false))
            .collect();
        let cmp = RunCompare {
            head_run_id: Uuid::nil(),
            base_run_id: Uuid::from_u128(1),
            total: 7,
            limit: 200,
            offset: 0,
            items,
        };
        let md = render_markdown(
            &summary(0, 7, 0),
            "https://app/runs/6",
            Some(&cmp),
            &[],
            false,
        );
        assert!(md.contains("### Newly failing (7)"));
        assert!(md.contains("…and 2 more"));
    }

    #[test]
    fn blocking_new_failures_ignores_flaky() {
        assert!(!has_blocking_new_failures(&[item(
            "newly_failing",
            "a",
            true
        )]));
        assert!(has_blocking_new_failures(&[item(
            "newly_failing",
            "a",
            false
        )]));
        assert!(!has_blocking_new_failures(&[item("fixed", "a", false)]));
        assert!(!has_blocking_new_failures(&[]));
    }

    #[test]
    fn status_count_reads_i64() {
        let v = json!({"failed": 3, "passed": 1});
        assert_eq!(status_count(&v, "failed"), 3);
        assert_eq!(status_count(&v, "missing"), 0);
    }
}
