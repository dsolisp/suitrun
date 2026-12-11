//! One-click GitHub issue creation from a failure cluster.

use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::webhooks;

const MAX_STACK_CHARS: usize = 4_000;
const MAX_CASES: usize = 20;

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

/// Validate `owner/name` (GitHub slug rules; no URL tricks).
pub fn parse_repo(raw: &str) -> AppResult<(String, String)> {
    let raw = raw.trim();
    let Some((owner, name)) = raw.split_once('/') else {
        return Err(AppError::BadRequest(
            "github_repo must be owner/name".into(),
        ));
    };
    // Do not trim the parts: embedded whitespace/newlines must fail.
    if owner.is_empty()
        || name.is_empty()
        || name.contains('/')
        || !owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(AppError::BadRequest(
            "github_repo must be owner/name with safe slug characters".into(),
        ));
    }
    Ok((owner.to_string(), name.to_string()))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Build a markdown issue body (no secrets, no raw artifact bytes).
pub fn issue_markdown(
    run_id: Uuid,
    cluster_id: Uuid,
    public_url: Option<&str>,
    representative_text: &str,
    case_keys: &[String],
    flake_stats: &serde_json::Value,
) -> String {
    let mut body = String::new();
    body.push_str("## Failure\n\n```\n");
    body.push_str(&truncate(representative_text.trim(), MAX_STACK_CHARS));
    body.push_str("\n```\n\n");

    body.push_str("## Affected cases\n\n");
    if case_keys.is_empty() {
        body.push_str("_none_\n\n");
    } else {
        for key in case_keys.iter().take(MAX_CASES) {
            body.push_str("- `");
            body.push_str(key);
            body.push_str("`\n");
        }
        if case_keys.len() > MAX_CASES {
            body.push_str(&format!("- _…and {} more_\n", case_keys.len() - MAX_CASES));
        }
        body.push('\n');
    }

    if !flake_stats.is_null() {
        body.push_str("## Flake stats\n\n```json\n");
        body.push_str(&flake_stats.to_string());
        body.push_str("\n```\n\n");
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

/// POST `/repos/{owner}/{repo}/issues` via the SSRF-safe delivery client.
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
        // Never echo response bodies (may include token hints); keep status only.
        return Err(AppError::Unavailable(format!(
            "GitHub issue create failed with HTTP {status}"
        )));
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
        for bad in ["", "only", "a/b/c", "../x", "a/b space", "a/\nb"] {
            assert!(parse_repo(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn issue_markdown_caps_stack_and_cases() {
        let long = "x".repeat(MAX_STACK_CHARS + 50);
        let keys: Vec<_> = (0..MAX_CASES + 3).map(|i| format!("k{i}")).collect();
        let md = issue_markdown(
            Uuid::nil(),
            Uuid::from_u128(1),
            Some("https://suitrun.example"),
            &long,
            &keys,
            &json!({"is_flaky_candidate": true}),
        );
        assert!(md.contains("## Failure"));
        assert!(md.contains("…"));
        assert!(md.contains("and 3 more"));
        assert!(md.contains("Open cluster"));
        assert!(!md.contains("token"));
        assert!(md.contains("is_flaky_candidate"));
    }
}
