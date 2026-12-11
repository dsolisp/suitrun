//! Markdown / text rendering for run summary and compare (used by the Action comment).

use std::future::Future;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::Value;
use suitrun_api_types::{ClusterBrief, RunCompare, RunCompareItem, RunReportSummary};
use uuid::Uuid;

use crate::model::truncate_chars;

/// First line of every sticky PR comment; Action matches `startsWith` on bot comments.
pub const COMMENT_MARKER: &str = "<!-- suitrun-summary -->";

pub fn status_count(by_status: &Value, key: &str) -> i64 {
    by_status.get(key).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Blocking regressions: newly_failing and not flaky/quarantined.
fn has_blocking_new_failures(items: &[RunCompareItem]) -> bool {
    items
        .iter()
        .any(|i| i.bucket == "newly_failing" && !i.flaky_or_quarantined)
}

/// Exit check for `runs compare --fail-on-new-failures`.
pub fn compare_exit(cmp: &RunCompare, fail_on_new_failures: bool) -> Result<()> {
    if fail_on_new_failures && has_blocking_new_failures(&cmp.items) {
        bail!("newly failing cases vs base (use without --fail-on-new-failures to ignore)");
    }
    Ok(())
}

/// Page through compare API results until `total` items are collected.
pub async fn fetch_all_pages<E, F, Fut>(
    page_size: i64,
    mut fetch: F,
) -> std::result::Result<RunCompare, E>
where
    F: FnMut(i64) -> Fut,
    Fut: Future<Output = std::result::Result<RunCompare, E>>,
{
    let mut offset = 0_i64;
    let mut items = Vec::new();
    let mut head_run_id = None;
    let mut base_run_id = None;
    let mut total = 0_i64;
    loop {
        let page = fetch(offset).await?;
        if offset == 0 {
            total = page.total;
            head_run_id = Some(page.head_run_id);
            base_run_id = Some(page.base_run_id);
        }
        if page.items.is_empty() {
            break;
        }
        items.extend(page.items);
        if (items.len() as i64) >= total {
            break;
        }
        offset += page_size;
    }
    Ok(RunCompare {
        head_run_id: head_run_id.unwrap_or(Uuid::nil()),
        base_run_id: base_run_id.unwrap_or(Uuid::nil()),
        items,
        total,
        limit: page_size,
        offset: 0,
    })
}

/// Fetch clusters for a markdown summary.
///
/// Zero failures → no wait. Open run → pending without fetching. Closed run polls
/// until clusters appear or `wait_clusters_secs` elapses (`0` still fetches once).
/// `now` / `sleep` are injectable so unit tests can fake the clock.
pub async fn resolve_clusters<E, F, Fut, S, SFut, N>(
    fail_count: i64,
    run_closed: bool,
    wait_clusters_secs: u64,
    mut fetch: F,
    mut sleep: S,
    mut now: N,
) -> std::result::Result<(Vec<ClusterBrief>, bool), E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<Vec<ClusterBrief>, E>>,
    S: FnMut(Duration) -> SFut,
    SFut: Future<Output = ()>,
    N: FnMut() -> Instant,
{
    if fail_count <= 0 {
        return Ok((Vec::new(), false));
    }
    if !run_closed {
        return Ok((Vec::new(), true));
    }
    let deadline = now() + Duration::from_secs(wait_clusters_secs);
    loop {
        let clusters = fetch().await?;
        if !clusters.is_empty() {
            return Ok((clusters, false));
        }
        if now() >= deadline {
            return Ok((Vec::new(), true));
        }
        sleep(Duration::from_millis(500)).await;
    }
}

fn flatten_ws(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            '\n' | '\r' => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Sanitize text for a single backtick code span (keys, signatures, statuses).
/// Flatten newlines; neutralize backticks only so `_`, `/`, `[]` stay intact.
pub fn md_code(raw: &str) -> String {
    flatten_ws(raw).replace('`', "'")
}

/// Sanitize non-code markdown text (e.g. bold labels) with backslash escapes.
pub fn md_text(raw: &str) -> String {
    let flat = flatten_ws(raw);
    let mut out = String::with_capacity(flat.len());
    for c in flat.chars() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '#' | '|' => {
                out.push('\\');
                out.push(c);
            }
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '@' => out.push_str("&#64;"),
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
                    md_code(&item.external_key),
                    md_code(item.head_status.as_deref().unwrap_or("?")),
                    md_code(item.base_status.as_deref().unwrap_or("?"))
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
            let label = md_text(c.effective_label.as_deref().unwrap_or("unlabeled"));
            let sig = truncate_chars(&md_code(&c.signature), 60);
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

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

    fn page(offset: i64, total: i64, keys: &[&str]) -> RunCompare {
        RunCompare {
            head_run_id: Uuid::from_u128(1),
            base_run_id: Uuid::from_u128(2),
            total,
            limit: 2,
            offset,
            items: keys
                .iter()
                .map(|k| item("newly_failing", k, false))
                .collect(),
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
        assert!(md.contains("**product\\_bug** (3)"), "{md}");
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
    fn md_code_preserves_key_chars_and_neutralizes_backticks() {
        assert_eq!(md_code("a`b\n_c[d]/e"), "a'b _c[d]/e");
        assert_eq!(md_code("  login.spec  "), "login.spec");
    }

    #[test]
    fn md_text_backslash_escapes_markdown() {
        assert_eq!(md_text("lab`*el_#"), r"lab\`\*el\_\#");
        assert_eq!(md_text("a[b]|c\\d"), r"a\[b\]\|c\\d");
        assert_eq!(md_text("product_bug"), r"product\_bug");
        assert_eq!(md_text("@user <b>x</b>"), "&#64;user &lt;b&gt;x&lt;/b&gt;");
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
                "- `a'b @user <script>|x[y]*_#\\z` — failed (was passed) _(flaky/quarantined)_"
            ),
            "{md}"
        );
        assert!(
            !md.contains("`a'b\n"),
            "raw newline must not survive in key: {md}"
        );
        assert!(md.contains(r"**lab\`\*el\_\#**"), "{md}");
        assert!(md.contains("`sig'@evil`"), "{md}");
        let text = render_compare_text(&cmp);
        assert!(text.contains(" *"), "flaky marker in compare text: {text}");
    }

    #[tokio::test]
    async fn fetch_all_pages_advances_offset_until_total() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let cmp = fetch_all_pages(2, |offset| {
            let calls_c = calls_c.clone();
            async move {
                calls_c.fetch_add(1, Ordering::SeqCst);
                Ok::<_, &'static str>(match offset {
                    0 => page(0, 5, &["a", "b"]),
                    2 => page(2, 5, &["c", "d"]),
                    4 => page(4, 5, &["e"]),
                    other => panic!("unexpected offset {other}"),
                })
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(cmp.total, 5);
        assert_eq!(cmp.items.len(), 5);
        assert_eq!(
            cmp.items
                .iter()
                .map(|i| i.external_key.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c", "d", "e"]
        );
    }

    #[tokio::test]
    async fn fetch_all_pages_stops_on_empty_page() {
        let cmp = fetch_all_pages(200, |offset| async move {
            Ok::<_, &'static str>(if offset == 0 {
                page(0, 0, &[])
            } else {
                panic!("should not fetch offset {offset}")
            })
        })
        .await
        .unwrap();
        assert_eq!(cmp.total, 0);
        assert!(cmp.items.is_empty());
    }

    #[test]
    fn compare_exit_respects_flag_and_flaky() {
        let blocking = RunCompare {
            head_run_id: Uuid::nil(),
            base_run_id: Uuid::from_u128(1),
            total: 1,
            limit: 200,
            offset: 0,
            items: vec![item("newly_failing", "a", false)],
        };
        let flaky = RunCompare {
            items: vec![item("newly_failing", "a", true)],
            ..blocking.clone()
        };
        assert!(compare_exit(&blocking, true).is_err());
        assert!(compare_exit(&blocking, false).is_ok());
        assert!(compare_exit(&flaky, true).is_ok());
        assert!(compare_exit(
            &RunCompare {
                items: vec![],
                total: 0,
                ..blocking
            },
            true
        )
        .is_ok());
    }

    struct FakeClock {
        clock: Arc<std::sync::Mutex<Instant>>,
        sleeps: Arc<AtomicUsize>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                clock: Arc::new(std::sync::Mutex::new(Instant::now())),
                sleeps: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn now_fn(&self) -> impl FnMut() -> Instant {
            let clock = self.clock.clone();
            move || *clock.lock().unwrap()
        }

        fn sleep_fn(&self) -> impl FnMut(Duration) -> std::future::Ready<()> {
            let clock = self.clock.clone();
            let sleeps = self.sleeps.clone();
            move |d: Duration| {
                sleeps.fetch_add(1, Ordering::SeqCst);
                *clock.lock().unwrap() += d;
                std::future::ready(())
            }
        }
    }

    #[tokio::test]
    async fn resolve_clusters_skips_zero_failures_and_open_runs() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let (clusters, pending) = resolve_clusters(
            0,
            true,
            10,
            || {
                let f = f.clone();
                async move {
                    f.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, &'static str>(vec![])
                }
            },
            |_| async {},
            Instant::now,
        )
        .await
        .unwrap();
        assert!(clusters.is_empty());
        assert!(!pending);
        assert_eq!(fetches.load(Ordering::SeqCst), 0);

        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let (clusters, pending) = resolve_clusters(
            2,
            false,
            10,
            || {
                let f = f.clone();
                async move {
                    f.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, &'static str>(vec![])
                }
            },
            |_| async {},
            Instant::now,
        )
        .await
        .unwrap();
        assert!(clusters.is_empty());
        assert!(pending);
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn resolve_clusters_fetches_once_when_wait_is_zero() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let (clusters, pending) = resolve_clusters(
            1,
            true,
            0,
            || {
                let f = f.clone();
                async move {
                    f.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, &'static str>(vec![])
                }
            },
            |_| async { panic!("must not sleep when wait is 0") },
            Instant::now,
        )
        .await
        .unwrap();
        assert!(clusters.is_empty());
        assert!(pending);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        let (clusters, pending) = resolve_clusters(
            1,
            true,
            0,
            || async {
                Ok::<_, &'static str>(vec![ClusterBrief {
                    signature: "s".into(),
                    size: 1,
                    effective_label: None,
                }])
            },
            |_| async { panic!("must not sleep") },
            Instant::now,
        )
        .await
        .unwrap();
        assert_eq!(clusters.len(), 1);
        assert!(!pending);
    }

    #[tokio::test]
    async fn resolve_clusters_polls_until_cluster_with_wait() {
        let clock = FakeClock::new();
        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let (clusters, pending) = resolve_clusters(
            1,
            true,
            5,
            || {
                let f = f.clone();
                async move {
                    let n = f.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok::<_, &'static str>(if n < 3 {
                        vec![]
                    } else {
                        vec![ClusterBrief {
                            signature: "late".into(),
                            size: 2,
                            effective_label: None,
                        }]
                    })
                }
            },
            clock.sleep_fn(),
            clock.now_fn(),
        )
        .await
        .unwrap();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].signature, "late");
        assert!(!pending);
        assert_eq!(fetches.load(Ordering::SeqCst), 3);
        assert_eq!(clock.sleeps.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn resolve_clusters_pending_when_wait_deadline_elapses() {
        let clock = FakeClock::new();
        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let (clusters, pending) = resolve_clusters(
            1,
            true,
            5,
            || {
                let f = f.clone();
                async move {
                    f.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, &'static str>(vec![])
                }
            },
            clock.sleep_fn(),
            clock.now_fn(),
        )
        .await
        .unwrap();
        assert!(clusters.is_empty());
        assert!(pending);
        assert!(fetches.load(Ordering::SeqCst) > 1);
        assert!(clock.sleeps.load(Ordering::SeqCst) >= 1);
        // 5s budget / 500ms sleep ⇒ 10 sleeps before deadline trip on next poll.
        assert_eq!(clock.sleeps.load(Ordering::SeqCst), 10);
        assert_eq!(fetches.load(Ordering::SeqCst), 11);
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
