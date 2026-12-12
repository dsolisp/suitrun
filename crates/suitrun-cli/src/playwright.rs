//! Playwright JSON report → bulk result items and artifact plans.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::model::{
    blank_to_none, cap_raw_failure, decode_b64, infer_error_type, join_parts, readable_comment,
    strip_ansi, ArtifactBody, ParsedCase, PlannedArtifact, RawFailure,
};

#[derive(Debug, Deserialize)]
struct Report {
    suites: Vec<Suite>,
}

#[derive(Debug, Deserialize)]
struct Suite {
    title: Option<String>,
    file: Option<String>,
    #[serde(default)]
    specs: Vec<Spec>,
    #[serde(default)]
    suites: Vec<Suite>,
}

#[derive(Debug, Deserialize)]
struct Spec {
    #[serde(default)]
    title: String,
    file: Option<String>,
    #[serde(default)]
    tests: Vec<PwTest>,
}

#[derive(Debug, Deserialize)]
struct PwTest {
    #[serde(rename = "projectName")]
    project_name: Option<String>,
    #[serde(default)]
    results: Vec<PwResult>,
}

#[derive(Debug, Deserialize)]
struct PwResult {
    status: Option<String>,
    duration: Option<f64>,
    retry: Option<i64>,
    #[serde(default)]
    errors: Vec<PwError>,
    error: Option<PwError>,
    #[serde(default)]
    stdout: Stdio,
    #[serde(default)]
    stderr: Stdio,
    #[serde(default)]
    attachments: Vec<PwAttachment>,
}

#[derive(Debug, Deserialize)]
struct PwError {
    message: Option<String>,
    stack: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum Stdio {
    #[default]
    Missing,
    Text(String),
    Chunks(Vec<StdioChunk>),
}

#[derive(Debug, Deserialize)]
struct StdioChunk {
    text: Option<String>,
    buffer: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PwAttachment {
    name: Option<String>,
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    path: Option<String>,
    body: Option<String>,
}

/// `retry` is 0-based in Playwright and becomes a 1-based `attempt`.
/// Attachment paths are resolved relative to `report_dir`, then the process
/// working directory. A path that does not exist is kept so a later upload can
/// report it.
pub fn parse_playwright_report(text: &str, report_dir: &Path) -> Result<Vec<ParsedCase>> {
    let root: Report = serde_json::from_str(text)
        .context("Playwright JSON has no suites array; pass the JSON reporter output")?;
    let mut cases = Vec::new();
    for suite in &root.suites {
        walk_suite(suite, None, &[], report_dir, &mut cases);
    }
    Ok(cases)
}

fn walk_suite(
    suite: &Suite,
    inherited_file: Option<&str>,
    suite_titles: &[String],
    report_dir: &Path,
    out: &mut Vec<ParsedCase>,
) {
    let file_owned = suite
        .file
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_path_sep);
    let file = file_owned.as_deref().or(inherited_file);
    let mut titles = suite_titles.to_vec();
    if let Some(title) = suite
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let base = file.map(path_basename);
        let duplicates_file =
            suite_titles.is_empty() && (base.as_deref() == Some(title) || file == Some(title));
        if !duplicates_file {
            titles.push(title.to_string());
        }
    }
    for spec in &suite.specs {
        push_spec(spec, file, &titles, report_dir, out);
    }
    for child in &suite.suites {
        walk_suite(child, file, &titles, report_dir, out);
    }
}

fn push_spec(
    spec: &Spec,
    inherited_file: Option<&str>,
    suite_titles: &[String],
    report_dir: &Path,
    out: &mut Vec<ParsedCase>,
) {
    let title = spec.title.trim().to_string();
    let file_owned = spec
        .file
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_path_sep);
    let file = file_owned.as_deref().or(inherited_file).unwrap_or("");
    for test in &spec.tests {
        let project = test.project_name.as_deref().unwrap_or("").trim();
        for result in &test.results {
            if let Some(case) = one_result(project, file, suite_titles, &title, result, report_dir)
            {
                out.push(case);
            }
        }
    }
}

/// Normalize `\` → `/` so Linux and Windows reports share the same keys.
pub fn normalize_path_sep(path: &str) -> String {
    path.replace('\\', "/")
}

fn path_basename(path: &str) -> String {
    let norm = normalize_path_sep(path);
    norm.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

fn one_result(
    project: &str,
    file: &str,
    suite_titles: &[String],
    title: &str,
    result: &PwResult,
    report_dir: &Path,
) -> Option<ParsedCase> {
    if title.is_empty() && file.is_empty() && project.is_empty() {
        return None;
    }
    let errors = error_list(result);
    let status_raw = result.status.as_deref().unwrap_or("");
    let status = map_status(status_raw, !errors.is_empty());
    let stdout = stdio_text(&result.stdout);
    let stderr = stdio_text(&result.stderr);
    let mut raw = raw_from_errors(&errors, stdout, stderr);
    if let Some(raw) = raw.as_mut() {
        cap_raw_failure(raw);
    }
    let raw = raw.filter(|item| !item.is_empty());
    let comment = if status == "failed" {
        readable_comment(
            raw.as_ref().and_then(|item| item.failure_type.as_deref()),
            raw.as_ref().and_then(|item| item.message.as_deref()),
            raw.as_ref().and_then(|item| item.stack.as_deref()),
        )
    } else {
        String::new()
    };
    let case_title = if title.is_empty() {
        file.to_string()
    } else {
        title.to_string()
    };
    Some(ParsedCase {
        external_key: external_key(project, file, suite_titles, &case_title),
        title: case_title,
        status: status.to_string(),
        comment,
        elapsed_ms: duration_ms(result.duration),
        attempt: retry_to_attempt(result.retry),
        raw_failure: raw,
        artifacts: attachments(&result.attachments, report_dir),
    })
}

pub fn external_key(project: &str, file: &str, suite_titles: &[String], title: &str) -> String {
    let mut parts = Vec::new();
    if !project.is_empty() {
        parts.push(project.to_string());
    }
    if !file.is_empty() {
        parts.push(file.to_string());
    }
    parts.extend(suite_titles.iter().cloned());
    if !title.is_empty() && parts.last().is_none_or(|last| last != title) {
        parts.push(title.to_string());
    }
    parts.join(" > ")
}

fn error_list(result: &PwResult) -> Vec<&PwError> {
    if !result.errors.is_empty() {
        return result.errors.iter().collect();
    }
    if let Some(error) = &result.error {
        return vec![error];
    }
    Vec::new()
}

fn raw_from_errors(errors: &[&PwError], stdout: String, stderr: String) -> Option<RawFailure> {
    let mut messages = Vec::new();
    let mut stacks = Vec::new();
    let mut failure_type = None;
    for error in errors {
        let message = strip_ansi(error.message.as_deref().unwrap_or(""))
            .trim()
            .to_string();
        let stack = strip_ansi(error.stack.as_deref().unwrap_or(""))
            .trim()
            .to_string();
        if message.is_empty() && stack.is_empty() {
            continue;
        }
        if failure_type.is_none() {
            let source = if message.is_empty() {
                stack.as_str()
            } else {
                message.as_str()
            };
            failure_type = infer_error_type(source);
        }
        if !message.is_empty() {
            messages.push(message);
        }
        if !stack.is_empty() {
            stacks.push(stack);
        }
    }
    let raw = RawFailure {
        failure_type,
        message: join_parts(&messages),
        stack: join_parts(&stacks),
        stdout: blank_to_none(strip_ansi(&stdout)),
        stderr: blank_to_none(strip_ansi(&stderr)),
    };
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn map_status(status: &str, has_errors: bool) -> &'static str {
    match status {
        "passed" => "passed",
        "skipped" => "blocked",
        "failed" | "timedOut" | "timedout" | "interrupted" => "failed",
        "" if has_errors => "failed",
        "" => "passed",
        _ => "failed",
    }
}

fn retry_to_attempt(retry: Option<i64>) -> Option<i32> {
    let value = retry?;
    if value < 0 {
        return None;
    }
    i32::try_from(value).ok().map(|n| n.saturating_add(1))
}

fn duration_ms(duration: Option<f64>) -> Option<i32> {
    let ms = duration?;
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    if ms > i32::MAX as f64 {
        Some(i32::MAX)
    } else {
        Some(ms.round() as i32)
    }
}

fn stdio_text(value: &Stdio) -> String {
    match value {
        Stdio::Missing => String::new(),
        Stdio::Text(text) => text.clone(),
        Stdio::Chunks(items) => {
            let mut out = String::new();
            for item in items {
                if let Some(text) = &item.text {
                    out.push_str(text);
                } else if let Some(buffer) = &item.buffer {
                    if let Some(bytes) = decode_b64(buffer) {
                        out.push_str(&String::from_utf8_lossy(&bytes));
                    }
                }
            }
            out
        }
    }
}

fn attachments(items: &[PwAttachment], report_dir: &Path) -> Vec<PlannedArtifact> {
    let mut out = Vec::new();
    for item in items {
        let name = item.name.as_deref().unwrap_or("");
        let content_type = item
            .content_type
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("application/octet-stream");
        let kind = infer_artifact_kind(name, content_type).to_string();
        let path = item.path.as_deref().filter(|value| !value.is_empty());
        let inline = item
            .body
            .as_deref()
            .and_then(decode_b64)
            .filter(|bytes| !bytes.is_empty());
        if let Some(path) = path {
            let resolved = resolve_report_path(report_dir, path);
            if resolved.is_file() || inline.is_none() {
                let filename = resolved
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| fallback_filename(name, content_type));
                if resolved.is_file() {
                    out.push(PlannedArtifact {
                        kind,
                        filename,
                        content_type: content_type.to_string(),
                        body: ArtifactBody::Path(resolved),
                    });
                    continue;
                }
                if inline.is_none() {
                    out.push(PlannedArtifact {
                        kind,
                        filename,
                        content_type: content_type.to_string(),
                        body: ArtifactBody::Path(resolved),
                    });
                    continue;
                }
            }
        }
        if let Some(bytes) = inline {
            out.push(PlannedArtifact {
                kind,
                filename: fallback_filename(name, content_type),
                content_type: content_type.to_string(),
                body: ArtifactBody::Bytes(bytes),
            });
        }
    }
    out
}

pub fn resolve_report_path(report_dir: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        return path;
    }
    let beside = report_dir.join(&path);
    if beside.is_file() {
        return beside;
    }
    if path.is_file() {
        return path;
    }
    beside
}

pub fn infer_artifact_kind(name: &str, content_type: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    let content_type = content_type.to_ascii_lowercase();
    if name.contains("screenshot") {
        "screenshot"
    } else if name.contains("trace") {
        "trace"
    } else if name.contains("video") {
        "video"
    } else if content_type.starts_with("image/") {
        "screenshot"
    } else if content_type.starts_with("video/") {
        "video"
    } else if name.contains("stdout")
        || name.contains("stderr")
        || name.contains("log")
        || name.contains("error-context")
        || content_type.starts_with("text/")
    {
        "log"
    } else {
        "other"
    }
}

fn fallback_filename(name: &str, content_type: &str) -> String {
    let ext = match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/webm" => "webm",
        "video/mp4" => "mp4",
        "application/zip" => "zip",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/markdown" => "md",
        "application/json" => "json",
        _ => "bin",
    };
    format!("{}.{ext}", sanitize_stem(name))
}

fn sanitize_stem(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if out.len() >= 80 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('_');
        }
    }
    if out.is_empty() {
        "artifact".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ArtifactBody, CiContext};
    use std::path::PathBuf;

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures")
    }

    #[test]
    fn fixture_external_keys_match_shared_golden() {
        // Shared with packages/playwright-reporter (key-matrix + golden keys).
        let dir = fixtures_dir();
        let text = std::fs::read_to_string(dir.join("playwright-key-matrix.json")).unwrap();
        let cases = parse_playwright_report(&text, &dir).unwrap();
        let expected: Vec<String> = serde_json::from_str(
            &std::fs::read_to_string(dir.join("playwright-external-keys.json")).unwrap(),
        )
        .unwrap();
        let keys: Vec<String> = cases.into_iter().map(|c| c.external_key).collect();
        assert_eq!(keys, expected);
    }

    #[test]
    fn windows_separators_normalize_in_external_key() {
        assert_eq!(
            normalize_path_sep(r"tests\nested\win.spec.ts"),
            "tests/nested/win.spec.ts"
        );
        let key = external_key(
            "webkit",
            &normalize_path_sep(r"tests\nested\win.spec.ts"),
            &[],
            "handles windows paths & specials",
        );
        assert_eq!(
            key,
            "webkit > tests/nested/win.spec.ts > handles windows paths & specials"
        );
    }

    #[test]
    fn strip_ansi_in_comment() {
        use crate::model::{readable_comment, strip_ansi};
        assert_eq!(strip_ansi("\u{1b}[31mError\u{1b}[0m: boom"), "Error: boom");
        assert_eq!(strip_ansi("\u{1b}[2KError: timed out"), "Error: timed out");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}Error: boom"), "Error: boom");
        let stripped = strip_ansi("\u{1b}[31mError: boom\u{1b}[0m");
        assert_eq!(
            readable_comment(Some("Error"), Some(&stripped), None),
            "Error: boom"
        );
    }

    #[test]
    fn strip_ansi_once_leaves_csi_inside_malformed_osc() {
        use crate::model::strip_ansi;
        // CSI nested in an OSC that aborts on inner ESC — single strip only removes CSI.
        let input = "\u{1b}]8;;u\u{1b}[31m\u{7}Error: z";
        let once = strip_ansi(input);
        assert_eq!(once, "\u{1b}]8;;u\u{7}Error: z");
        assert_ne!(once, "Error: z");
        // A second pass would eat the leftover OSC — callers must strip exactly once.
        assert_eq!(strip_ansi(&once), "Error: z");
    }

    #[test]
    fn shared_failure_text_cases() {
        use crate::model::{infer_error_type, readable_comment, strip_ansi};
        let dir = fixtures_dir();
        let cases: Vec<serde_json::Value> = serde_json::from_str(
            &std::fs::read_to_string(dir.join("failure-text-cases.json")).unwrap(),
        )
        .unwrap();
        for case in cases {
            let input = case["input"].as_str().unwrap();
            let stripped = strip_ansi(input);
            assert_eq!(
                stripped,
                case["strip_ansi"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            let inferred = infer_error_type(&stripped);
            let expected_ty = case["infer_error_type"].as_str();
            assert_eq!(inferred.as_deref(), expected_ty, "{}", case["name"]);
            let comment = readable_comment(inferred.as_deref(), Some(&stripped), None);
            assert_eq!(
                comment,
                case["comment"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn cap_text_utf8_bytes_and_emoji() {
        use crate::model::{cap_text, RAW_TEXT_LIMIT};
        let emoji = "😀";
        assert_eq!(emoji.len(), 4);
        let s = format!("{}{}", "a".repeat(RAW_TEXT_LIMIT - 2), emoji);
        assert!(s.len() > RAW_TEXT_LIMIT);
        let capped = cap_text(s.clone(), RAW_TEXT_LIMIT);
        assert!(capped.ends_with("…[truncated]"));
        assert_ne!(capped, s, "oversized input must truncate");
        let prefix = capped.trim_end_matches("\n…[truncated]");
        // Input was (LIMIT-2) ASCII + 4-byte emoji; truncation drops the emoji.
        assert_eq!(prefix.len(), RAW_TEXT_LIMIT - 2);
        assert!(prefix.len() <= RAW_TEXT_LIMIT);
        assert!(!prefix.contains('😀'));
    }

    #[test]
    fn fixture_maps_retry_screenshot_and_trace() {
        let dir = fixtures_dir();
        let text = std::fs::read_to_string(dir.join("playwright-report.json")).unwrap();
        let cases = parse_playwright_report(&text, &dir).unwrap();
        assert_eq!(cases.len(), 2);

        let first = &cases[0];
        assert_eq!(first.status, "failed");
        assert_eq!(first.attempt, Some(1));
        assert_eq!(first.elapsed_ms, Some(1500));
        assert_eq!(first.title, "shows an error banner");
        assert_eq!(
            first.external_key,
            "chromium > tests/login.spec.ts > login > shows an error banner"
        );
        assert_eq!(first.comment, "Error: expect(locator).toBeVisible() failed");
        assert!(!first.comment.contains("Expected: visible"));
        assert!(!first.comment.contains("/work/tests/login.spec.ts"));
        let raw = first.raw_failure.as_ref().unwrap();
        assert_eq!(raw.failure_type.as_deref(), Some("Error"));
        assert!(raw
            .message
            .as_deref()
            .unwrap()
            .contains("Expected: visible"));
        assert!(raw.message.as_deref().unwrap().contains("Received: hidden"));
        assert!(raw
            .stack
            .as_deref()
            .unwrap()
            .contains("login.spec.ts:18:24"));
        assert_eq!(raw.stdout.as_deref(), Some("navigated to /login"));
        assert_eq!(raw.stderr.as_deref(), Some("console.warn: slow response"));
        assert_eq!(first.artifacts.len(), 2);
        assert_eq!(first.artifacts[0].kind, "screenshot");
        assert_eq!(first.artifacts[0].filename, "screenshot.png");
        assert_eq!(first.artifacts[1].kind, "trace");
        assert_eq!(first.artifacts[1].filename, "trace.zip");
        match &first.artifacts[0].body {
            ArtifactBody::Path(path) => assert!(path.is_file(), "{}", path.display()),
            ArtifactBody::Bytes(_) => panic!("screenshot should be a file"),
        }
        match &first.artifacts[1].body {
            ArtifactBody::Path(path) => assert!(path.is_file(), "{}", path.display()),
            ArtifactBody::Bytes(_) => panic!("trace should be a file"),
        }

        let retry = &cases[1];
        assert_eq!(retry.status, "failed");
        assert_eq!(retry.attempt, Some(2));
        assert_eq!(retry.elapsed_ms, Some(800));
        assert!(retry.artifacts.is_empty());
        assert!(retry.raw_failure.as_ref().unwrap().stdout.is_none());

        let ctx = CiContext {
            env: Some("ci".into()),
            commit_sha: Some("deadbeef".into()),
            branch: Some("main".into()),
            attempt: Some(9),
        };
        let item = first.to_bulk_item(&ctx);
        assert_eq!(item.attempt, Some(1));
        assert_eq!(item.commit_sha.as_deref(), Some("deadbeef"));
        assert_eq!(item.branch.as_deref(), Some("main"));
        assert_eq!(item.env.as_deref(), Some("ci"));
        assert!(item.error_signature.is_none());
    }

    #[test]
    fn snippet_maps_timeout_skip_video_log_and_inline_bytes() {
        let json = r#"{
          "suites": [{
            "title": "flat.spec.ts",
            "file": "flat.spec.ts",
            "specs": [
              {
                "title": "times out",
                "tests": [{
                  "projectName": "",
                  "results": [{
                    "status": "timedOut",
                    "duration": 30000,
                    "retry": 0,
                    "error": {"message": "TimeoutError: locator.click: Timeout 30000ms exceeded"},
                    "stdout": [{"buffer": "aGk="}],
                    "attachments": [
                      {"name": "video", "contentType": "video/webm", "path": "missing/video.webm"},
                      {"name": "error-context", "contentType": "text/markdown", "body": "aGk="}
                    ]
                  }]
                }]
              },
              {
                "title": "not run",
                "tests": [{
                  "results": [{"status": "skipped", "duration": 0, "retry": 2}]
                }]
              }
            ]
          }]
        }"#;
        let cases = parse_playwright_report(json, Path::new("/no/such/report/dir")).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].status, "failed");
        assert_eq!(cases[0].attempt, Some(1));
        assert_eq!(
            cases[0]
                .raw_failure
                .as_ref()
                .unwrap()
                .failure_type
                .as_deref(),
            Some("TimeoutError")
        );
        assert_eq!(
            cases[0].raw_failure.as_ref().unwrap().stdout.as_deref(),
            Some("hi")
        );
        assert_eq!(
            cases[0].comment,
            "TimeoutError: locator.click: Timeout 30000ms exceeded"
        );
        assert_eq!(cases[0].artifacts.len(), 2);
        assert_eq!(cases[0].artifacts[0].kind, "video");
        match &cases[0].artifacts[0].body {
            ArtifactBody::Path(path) => {
                assert!(path.ends_with("missing/video.webm") || path.ends_with("video.webm"));
            }
            ArtifactBody::Bytes(_) => panic!("missing video stays a path"),
        }
        assert_eq!(cases[0].artifacts[1].kind, "log");
        match &cases[0].artifacts[1].body {
            ArtifactBody::Bytes(bytes) => assert_eq!(bytes, b"hi"),
            ArtifactBody::Path(_) => panic!("inline body"),
        }
        assert_eq!(cases[1].status, "blocked");
        assert_eq!(cases[1].attempt, Some(3));
        assert!(cases[1].raw_failure.is_none());
        assert_eq!(cases[0].external_key, "flat.spec.ts > times out");
    }

    #[test]
    fn kind_inference() {
        assert_eq!(infer_artifact_kind("screenshot", "image/png"), "screenshot");
        assert_eq!(infer_artifact_kind("trace", "application/zip"), "trace");
        assert_eq!(infer_artifact_kind("video", "video/webm"), "video");
        assert_eq!(infer_artifact_kind("error-context", "text/markdown"), "log");
        assert_eq!(infer_artifact_kind("page", "image/png"), "screenshot");
        assert_eq!(
            infer_artifact_kind("notes", "application/octet-stream"),
            "other"
        );
    }
}
