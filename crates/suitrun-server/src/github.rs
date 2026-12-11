//! One-click GitHub issue creation from a failure cluster.

use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::text::truncate_chars;
use crate::webhooks;

const MAX_STACK_CHARS: usize = 4_000;
/// Cap on distinct case keys listed in a GitHub issue body.
pub(crate) const MAX_CASES: usize = 20;

#[derive(Debug, Clone)]
pub struct CreatedIssue {
    pub html_url: String,
    pub title: String,
    pub number: i64,
}

#[derive(Debug, Deserialize)]
struct GhIssue {
    html_url: String,
    title: String,
    number: i64,
}

fn is_safe_slug_part(part: &str, allow_dot: bool) -> bool {
    if part.is_empty() || part == "." || part == ".." || part.ends_with(".git") {
        return false;
    }
    part.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || (allow_dot && c == '.'))
}

/// Validate `owner/name` (GitHub slug rules; no URL tricks / path traversal).
pub fn parse_repo(raw: &str) -> AppResult<(String, String)> {
    let raw = raw.trim();
    let Some((owner, name)) = raw.split_once('/') else {
        return Err(AppError::BadRequest(
            "github_repo must be owner/name".into(),
        ));
    };
    // Do not trim the parts: embedded whitespace/newlines must fail.
    if !is_safe_slug_part(owner, false) || !is_safe_slug_part(name, true) {
        return Err(AppError::BadRequest(
            "github_repo must be owner/name with safe slug characters".into(),
        ));
    }
    Ok((owner.to_string(), name.to_string()))
}

/// Fence longer than any backtick run in `text` (min 3) so untrusted text cannot break out.
pub fn code_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut cur = 0usize;
    for c in text.chars() {
        if c == '`' {
            cur += 1;
            longest = longest.max(cur);
        } else {
            cur = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

/// Neutralize backticks and @mentions in untrusted case keys shown inline.
pub fn sanitize_case_key(key: &str) -> String {
    key.replace('`', "'").replace('@', "(at)")
}

/// Build a markdown issue body (no secrets, no raw artifact bytes).
/// `case_keys` must already be capped by the caller (`MAX_CASES`).
pub fn issue_markdown(
    run_id: Uuid,
    cluster_id: Uuid,
    public_url: Option<&str>,
    representative_text: &str,
    case_keys: &[String],
    case_key_total: usize,
    flake_stats: &serde_json::Value,
) -> String {
    let failure = truncate_chars(representative_text.trim(), MAX_STACK_CHARS);
    let fence = code_fence(&failure);
    let mut body = String::new();
    body.push_str("## Failure\n\n");
    body.push_str(&fence);
    body.push('\n');
    body.push_str(&failure);
    body.push('\n');
    body.push_str(&fence);
    body.push_str("\n\n");

    body.push_str("## Affected cases\n\n");
    if case_keys.is_empty() {
        body.push_str("_none_\n\n");
    } else {
        for key in case_keys {
            body.push_str("- `");
            body.push_str(&sanitize_case_key(key));
            body.push_str("`\n");
        }
        if case_key_total > case_keys.len() {
            body.push_str(&format!(
                "- _…and {} more_\n",
                case_key_total - case_keys.len()
            ));
        }
        body.push('\n');
    }

    if !flake_stats.is_null() {
        let json = flake_stats.to_string();
        let fence = code_fence(&json);
        body.push_str("## Flake stats\n\n");
        body.push_str(&fence);
        body.push_str("json\n");
        body.push_str(&json);
        body.push('\n');
        body.push_str(&fence);
        body.push_str("\n\n");
    }

    if let Some(base) = public_url.filter(|u| !u.is_empty()) {
        let link = format!("{base}/runs/{run_id}/triage?cluster={cluster_id}");
        body.push_str("## Suitrun\n\n");
        body.push_str(&format!("[Open cluster]({link})\n"));
    } else {
        body.push_str(&format!(
            "## Suitrun\n\nrun `{run_id}` · cluster `{cluster_id}`\n"
        ));
    }
    body
}

fn map_github_status(status: reqwest::StatusCode) -> AppError {
    match status.as_u16() {
        401 => {
            AppError::BadRequest("GitHub authentication failed (check SUITRUN_GITHUB_TOKEN)".into())
        }
        403 => AppError::BadRequest("GitHub denied access to this repository".into()),
        404 => AppError::BadRequest("GitHub repository not found or inaccessible".into()),
        422 => AppError::BadRequest("GitHub rejected the issue (validation error)".into()),
        code => AppError::Unavailable(format!("GitHub issue create failed with HTTP {code}")),
    }
}

/// POST `/repos/{owner}/{repo}/issues` via the SSRF-safe outbound client.
pub async fn create_issue(
    api_base: &str,
    token: &str,
    owner: &str,
    repo: &str,
    title: &str,
    body: &str,
) -> AppResult<CreatedIssue> {
    let base = api_base.trim_end_matches('/');
    let url = format!("{base}/repos/{owner}/{repo}/issues");
    let parsed = url::Url::parse(&url)
        .map_err(|e| AppError::BadRequest(format!("invalid GitHub API base: {e}")))?;
    // Production uses api.github.com (DNS-pinned). Tests may point at 127.0.0.1
    // with the same no-redirect / no-proxy builder (literal IP skips DNS pin).
    let http = webhooks::outbound_http_client(&parsed)
        .await
        .map_err(AppError::Unavailable)?;

    let resp = http
        .post(parsed)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "suitrun")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .bearer_auth(token)
        .json(&json!({
            "title": title,
            "body": body,
        }))
        .send()
        .await
        .map_err(|e| AppError::Unavailable(format!("GitHub request failed: {e}")))?;

    let status = resp.status();
    if !status.is_success() {
        // Never echo response bodies (may include token hints); keep status mapping only.
        return Err(map_github_status(status));
    }
    let issue: GhIssue = resp
        .json()
        .await
        .map_err(|e| AppError::Unavailable(format!("GitHub response: {e}")))?;
    if issue.html_url.is_empty() {
        return Err(AppError::Unavailable(
            "GitHub response missing html_url".into(),
        ));
    }
    Ok(CreatedIssue {
        html_url: issue.html_url,
        title: if issue.title.is_empty() {
            title.to_string()
        } else {
            issue.title
        },
        number: issue.number,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_repo_accepts_slugs() {
        assert_eq!(
            parse_repo("acme/widget").unwrap(),
            ("acme".into(), "widget".into())
        );
        assert_eq!(
            parse_repo(" org/my.repo_1 ").unwrap(),
            ("org".into(), "my.repo_1".into())
        );
    }

    #[test]
    fn parse_repo_rejects_traversal_urls_git_suffix_whitespace() {
        for bad in [
            "",
            "only",
            "a/b/c",
            "../x",
            "acme/..",
            "acme/.",
            "./repo",
            "acme/foo.git",
            "https://github.com/a/b",
            "a/b space",
            "a/\nb",
            " acme / widget ",
            "owner/ ",
            " /name",
        ] {
            assert!(parse_repo(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn code_fence_grows_past_longest_backtick_run() {
        assert_eq!(code_fence("plain"), "```");
        assert_eq!(code_fence("has ``` inside"), "````");
        assert_eq!(code_fence("````"), "`````");
    }

    #[test]
    fn sanitize_case_key_neutralizes_fence_and_mentions() {
        assert_eq!(sanitize_case_key("a`b@everyone"), "a'b(at)everyone");
    }

    #[test]
    fn issue_markdown_truncates_failure_to_literal_4000() {
        let long = "y".repeat(4500);
        let md = issue_markdown(
            Uuid::nil(),
            Uuid::from_u128(1),
            None,
            &long,
            &[],
            0,
            &json!(null),
        );
        let start = md.find("```\n").unwrap() + 4;
        let end = md[start..].find("\n```").unwrap() + start;
        let failure = &md[start..end];
        assert_eq!(failure.chars().count(), 4000);
        assert!(failure.ends_with('…'));
        assert!(failure.starts_with('y'));
    }

    #[test]
    fn issue_markdown_caps_stack_and_cases_and_escapes() {
        let long = "x".repeat(MAX_STACK_CHARS + 50);
        let mut keys: Vec<_> = (0..MAX_CASES - 1).map(|i| format!("k{i}")).collect();
        keys.push("case`x`@everyone".into());
        let md = issue_markdown(
            Uuid::nil(),
            Uuid::from_u128(1),
            Some("https://suitrun.example"),
            &format!("boom ``` fence\n{long}"),
            &keys,
            MAX_CASES + 3,
            &json!({"is_flaky_candidate": true}),
        );
        assert!(md.contains("## Failure"));
        assert!(md.contains("````"));
        assert!(md.contains("…"));
        assert!(md.contains("and 3 more"));
        assert!(md.contains("Open cluster"));
        assert!(md.contains("?cluster="));
        assert!(!md.contains("token"));
        assert!(md.contains("is_flaky_candidate"));
        assert!(md.contains("case'x'(at)everyone"));
        assert!(!md.contains("@everyone"));
    }
}
