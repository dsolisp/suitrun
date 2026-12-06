//! Post bulk results and upload per-result artifacts.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::model::{ArtifactBody, CiContext, ParsedCase, PlannedArtifact, MAX_ARTIFACT_BYTES};

#[derive(Debug, Clone)]
pub struct IngestOptions {
    pub dry_run: bool,
    pub strict: bool,
    pub idempotency_key: Option<String>,
    pub upload_artifacts: bool,
}

#[derive(Debug)]
pub struct IngestReport {
    pub raw_body: String,
    pub artifact_errors: Vec<String>,
    pub uploaded: usize,
    pub skipped_duplicates: usize,
}

/// Strict mode failed after the server returned a body. The CLI prints `raw_body` before exiting.
#[derive(Debug)]
pub struct StrictFailure {
    pub raw_body: String,
    pub message: String,
}

impl std::fmt::Display for StrictFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StrictFailure {}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub async fn ingest_cases(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    run_id: Uuid,
    cases: &[ParsedCase],
    ctx: &CiContext,
    opts: &IngestOptions,
) -> Result<IngestReport> {
    if cases.is_empty() {
        bail!("no test results to import");
    }
    let results: Vec<Value> = cases.iter().map(|case| case.to_bulk_item(ctx)).collect();
    let payload = json!({
        "dry_run": opts.dry_run,
        "match": "external_key_then_title",
        "results": results,
    });
    let endpoint = format!(
        "{}/api/v1/runs/{run_id}/results/bulk",
        base_url.trim_end_matches('/')
    );
    let mut req = client.post(&endpoint).bearer_auth(token).json(&payload);
    if let Some(key) = opts.idempotency_key.as_deref() {
        req = req.header("Idempotency-Key", key);
    }
    let resp = req.send().await.context("POST bulk results")?;
    let status = resp.status();
    let raw_body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("bulk ingest failed ({status}): {raw_body}");
    }

    let needs_body = opts.strict || (opts.upload_artifacts && !opts.dry_run);
    let body: Value = if needs_body {
        serde_json::from_str(&raw_body).context("parse bulk response")?
    } else {
        serde_json::from_str(&raw_body).unwrap_or(Value::Null)
    };

    if opts.strict {
        let unmatched = array_len(&body, "unmatched");
        let errors = array_len(&body, "errors");
        if unmatched > 0 || errors > 0 {
            return Err(StrictFailure {
                raw_body,
                message: format!("strict mode: {unmatched} unmatched, {errors} errors"),
            }
            .into());
        }
    }

    if opts.dry_run || !opts.upload_artifacts {
        return Ok(IngestReport {
            raw_body,
            artifact_errors: Vec::new(),
            uploaded: 0,
            skipped_duplicates: 0,
        });
    }

    let Some(created) = body
        .get("created_results")
        .and_then(|value| value.as_array())
    else {
        let planned: usize = cases.iter().map(|case| case.artifacts.len()).sum();
        let mut artifact_errors = Vec::new();
        if planned > 0 {
            artifact_errors
                .push("bulk response has no created_results; artifact upload skipped".into());
        }
        if opts.strict && !artifact_errors.is_empty() {
            return Err(StrictFailure {
                message: format!("strict mode: {}", artifact_errors.join("; ")),
                raw_body,
            }
            .into());
        }
        return Ok(IngestReport {
            raw_body,
            artifact_errors,
            uploaded: 0,
            skipped_duplicates: 0,
        });
    };

    let mut artifact_errors = Vec::new();
    let mut uploaded = 0usize;
    let mut skipped_duplicates = 0usize;
    let mut known_by_result: HashMap<String, HashSet<(String, String)>> = HashMap::new();

    for entry in created {
        let Some(index) = entry.get("index").and_then(|value| value.as_u64()) else {
            artifact_errors.push("created_results entry missing index".into());
            continue;
        };
        let Some(result_id) = entry.get("result_id").and_then(|value| value.as_str()) else {
            artifact_errors.push(format!("created_results[{index}] missing result_id"));
            continue;
        };
        let Some(case) = cases.get(index as usize) else {
            artifact_errors.push(format!("created_results index {index} is out of range"));
            continue;
        };
        if case.artifacts.is_empty() {
            continue;
        }
        if !known_by_result.contains_key(result_id) {
            match list_artifact_keys(client, base_url, token, result_id).await {
                Ok(keys) => {
                    known_by_result.insert(result_id.to_string(), keys);
                }
                Err(err) => {
                    artifact_errors.push(format!("{result_id}: list artifacts: {err:#}"));
                    continue;
                }
            }
        }
        for artifact in &case.artifacts {
            let known = known_by_result.get(result_id).cloned().unwrap_or_default();
            match upload_planned(client, base_url, token, result_id, artifact, &known).await {
                Ok(Upload::Stored { sha256, kind }) => {
                    uploaded += 1;
                    known_by_result
                        .entry(result_id.to_string())
                        .or_default()
                        .insert((kind, sha256));
                }
                Ok(Upload::Duplicate) => skipped_duplicates += 1,
                Err(err) => {
                    artifact_errors.push(format!("{result_id} {}: {err:#}", artifact.filename));
                }
            }
        }
    }

    if opts.strict && !artifact_errors.is_empty() {
        return Err(StrictFailure {
            message: format!(
                "strict mode: {} artifact upload(s) failed: {}",
                artifact_errors.len(),
                artifact_errors.join("; ")
            ),
            raw_body,
        }
        .into());
    }

    Ok(IngestReport {
        raw_body,
        artifact_errors,
        uploaded,
        skipped_duplicates,
    })
}

enum Upload {
    Stored { sha256: String, kind: String },
    Duplicate,
}

pub fn normalize_kind(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "screenshot" => Ok("screenshot"),
        "trace" => Ok("trace"),
        "video" => Ok("video"),
        "log" => Ok("log"),
        "other" => Ok("other"),
        _ => bail!("kind must be one of: screenshot, trace, video, log, other"),
    }
}

pub fn guess_content_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "webm" => "video/webm",
        "mp4" => "video/mp4",
        "zip" => "application/zip",
        "txt" | "log" => "text/plain",
        "json" => "application/json",
        "html" => "text/html",
        "md" => "text/markdown",
        _ => "application/octet-stream",
    }
}

pub async fn upload_artifact_file(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    result_id: Uuid,
    kind: &str,
    path: &std::path::Path,
    content_type: Option<&str>,
) -> Result<Value> {
    let kind = normalize_kind(kind)?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upload.bin")
        .to_string();
    let content_type = content_type
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| guess_content_type(path))
        .to_string();
    let artifact = PlannedArtifact {
        kind: kind.to_string(),
        filename,
        content_type,
        body: ArtifactBody::Path(path.to_path_buf()),
    };
    let result_id = result_id.to_string();
    let known = list_artifact_keys(client, base_url, token, &result_id).await?;
    match upload_planned(client, base_url, token, &result_id, &artifact, &known).await? {
        Upload::Duplicate => Ok(json!({
            "skipped": true,
            "reason": "duplicate",
            "kind": kind,
        })),
        Upload::Stored { sha256, .. } => Ok(json!({
            "uploaded": true,
            "kind": kind,
            "sha256": sha256,
            "result_id": result_id,
        })),
    }
}

async fn upload_planned(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    result_id: &str,
    artifact: &PlannedArtifact,
    known: &HashSet<(String, String)>,
) -> Result<Upload> {
    let (content_type, bytes) = load_artifact(artifact)?;
    let sha256 = sha256_hex(&bytes);
    if known.contains(&(artifact.kind.clone(), sha256.clone())) {
        return Ok(Upload::Duplicate);
    }
    let url = format!(
        "{}/api/v1/results/{result_id}/artifacts",
        base_url.trim_end_matches('/')
    );
    let part = file_part(&artifact.filename, &content_type, bytes)?;
    let form = reqwest::multipart::Form::new()
        .text("kind", artifact.kind.clone())
        .part("file", part);
    let resp = client
        .post(&url)
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("upload failed ({status}): {body}");
    }
    Ok(Upload::Stored {
        sha256,
        kind: artifact.kind.clone(),
    })
}

fn load_artifact(artifact: &PlannedArtifact) -> Result<(String, Vec<u8>)> {
    let bytes = match &artifact.body {
        ArtifactBody::Bytes(bytes) => bytes.clone(),
        ArtifactBody::Path(path) => {
            if !path.is_file() {
                bail!("artifact not found: {}", path.display());
            }
            let len = std::fs::metadata(path)
                .with_context(|| format!("stat {}", path.display()))?
                .len();
            if len > MAX_ARTIFACT_BYTES {
                bail!("artifact exceeds 64 MiB limit: {}", path.display());
            }
            std::fs::read(path).with_context(|| format!("read {}", path.display()))?
        }
    };
    if bytes.is_empty() {
        bail!("artifact is empty: {}", artifact.filename);
    }
    if bytes.len() as u64 > MAX_ARTIFACT_BYTES {
        bail!("artifact exceeds 64 MiB limit: {}", artifact.filename);
    }
    Ok((artifact.content_type.clone(), bytes))
}

fn file_part(
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<reqwest::multipart::Part> {
    let content_type =
        if content_type.contains('/') && !content_type.chars().any(|ch| ch.is_whitespace()) {
            content_type
        } else {
            "application/octet-stream"
        };
    reqwest::multipart::Part::bytes(bytes)
        .file_name(filename.to_string())
        .mime_str(content_type)
        .with_context(|| format!("content type {content_type}"))
}

async fn list_artifact_keys(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    result_id: &str,
) -> Result<HashSet<(String, String)>> {
    let url = format!(
        "{}/api/v1/results/{result_id}/artifacts",
        base_url.trim_end_matches('/')
    );
    let resp = client
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("list artifacts failed ({status}): {body}");
    }
    let parsed: Value = serde_json::from_str(&body).context("parse artifact list")?;
    let items = parsed
        .as_array()
        .context("artifact list was not an array")?;
    let mut keys = HashSet::new();
    for item in items {
        let Some(kind) = item.get("kind").and_then(|value| value.as_str()) else {
            continue;
        };
        let Some(sha) = item.get("sha256").and_then(|value| value.as_str()) else {
            continue;
        };
        keys.insert((kind.to_string(), sha.to_string()));
    }
    Ok(keys)
}

fn array_len(body: &Value, key: &str) -> usize {
    body.get(key)
        .and_then(|value| value.as_array())
        .map(|items| items.len())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::junit::parse_junit_xml;
    use crate::playwright::parse_playwright_report;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct Hit {
        method: String,
        path: String,
        headers: String,
        body: Vec<u8>,
    }

    struct TestServer {
        base: String,
        hits: Arc<Mutex<Vec<Hit>>>,
    }

    impl TestServer {
        async fn spawn(handler: impl Fn(&Hit) -> (u16, String) + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let hits = Arc::new(Mutex::new(Vec::new()));
            let recorded = hits.clone();
            tokio::spawn(async move {
                let handler = Arc::new(handler);
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let handler = handler.clone();
                    let recorded = recorded.clone();
                    tokio::spawn(async move {
                        if let Some(hit) = read_http(&mut socket).await {
                            let (status, body) = handler(&hit);
                            recorded.lock().unwrap().push(hit);
                            let reason = if status == 201 { "Created" } else { "OK" };
                            let response = format!(
                                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });
            Self { base, hits }
        }
    }

    async fn read_http(socket: &mut tokio::net::TcpStream) -> Option<Hit> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        let header_end = loop {
            let n = socket.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                break pos;
            }
            if buf.len() > 8 * 1024 * 1024 {
                return None;
            }
        };
        let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = header_text.split("\r\n");
        let request = lines.next()?;
        let mut parts = request.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut content_length = 0usize;
        for line in lines {
            let lower = line.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("content-length:") {
                content_length = rest.trim().parse().unwrap_or(0);
            }
        }
        let mut body = buf[header_end + 4..].to_vec();
        while body.len() < content_length {
            let n = socket.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(content_length);
        Some(Hit {
            method,
            path,
            headers: header_text,
            body,
        })
    }

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures")
    }

    fn opts(dry_run: bool, strict: bool) -> IngestOptions {
        IngestOptions {
            dry_run,
            strict,
            idempotency_key: Some("ci-job-1".into()),
            upload_artifacts: true,
        }
    }

    #[tokio::test]
    async fn dry_run_does_not_upload_even_if_ids_are_returned() {
        let server = TestServer::spawn(|hit| {
            assert_eq!(hit.method, "POST");
            assert!(hit.path.contains("/results/bulk"));
            (
                200,
                r#"{"created":0,"matched":1,"unmatched":[],"errors":[],"dry_run":true,"match":"external_key_then_title","created_results":[{"index":0,"result_id":"11111111-1111-1111-1111-111111111111","key":"k"}]}"#.into(),
            )
        })
        .await;
        let dir = fixtures_dir();
        let text = std::fs::read_to_string(dir.join("playwright-report.json")).unwrap();
        let cases = parse_playwright_report(&text, &dir).unwrap();
        let report = ingest_cases(
            &reqwest::Client::new(),
            &server.base,
            "token",
            Uuid::nil(),
            &cases,
            &CiContext::default(),
            &opts(true, false),
        )
        .await
        .unwrap();
        assert!(report.raw_body.contains("\"dry_run\":true"));
        assert_eq!(report.uploaded, 0);
        let hits = server.hits.lock().unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0]
            .headers
            .to_ascii_lowercase()
            .contains("idempotency-key: ci-job-1"));
        let payload: Value = serde_json::from_slice(&hits[0].body).unwrap();
        assert_eq!(payload["dry_run"], true);
        assert_eq!(payload["results"][0]["raw_failure"]["type"], "Error");
        assert_eq!(payload["results"][0]["attempt"], 1);
        assert_eq!(payload["results"][1]["attempt"], 2);
    }

    #[tokio::test]
    async fn strict_unmatched_skips_artifact_upload() {
        let server = TestServer::spawn(|_hit| {
            (
                200,
                r#"{"created":0,"matched":0,"unmatched":[{"index":0,"key":"missing","reason":"test not found in run"}],"errors":[],"dry_run":false,"match":"external_key_then_title","created_results":[]}"#.into(),
            )
        })
        .await;
        let cases = parse_junit_xml(include_str!("../fixtures/junit-failure.xml")).unwrap();
        let err = ingest_cases(
            &reqwest::Client::new(),
            &server.base,
            "token",
            Uuid::nil(),
            &cases,
            &CiContext {
                commit_sha: Some("abc".into()),
                branch: Some("main".into()),
                env: Some("ci".into()),
                attempt: None,
            },
            &opts(false, true),
        )
        .await
        .unwrap_err();
        let strict = err.downcast_ref::<StrictFailure>().unwrap();
        assert_eq!(strict.message, "strict mode: 1 unmatched, 0 errors");
        assert!(strict.raw_body.contains("unmatched"));
        let hits = server.hits.lock().unwrap();
        assert_eq!(hits.len(), 1);
        let payload: Value = serde_json::from_slice(&hits[0].body).unwrap();
        assert_eq!(payload["results"][1]["commit_sha"], "abc");
        assert_eq!(payload["results"][1]["env"], "ci");
        assert_eq!(payload["results"][1]["branch"], "main");
        assert_eq!(
            payload["results"][1]["raw_failure"]["type"],
            "org.junit.ComparisonFailure"
        );
        assert!(!payload["results"][1]["comment"]
            .as_str()
            .unwrap()
            .contains("NativeMethodAccessorImpl"));
    }

    #[tokio::test]
    async fn playwright_uploads_trace_and_skips_duplicate_screenshot() {
        let dir = fixtures_dir();
        let png = std::fs::read(dir.join("playwright/screenshot.png")).unwrap();
        let trace = std::fs::read(dir.join("playwright/trace.zip")).unwrap();
        let png_sha = sha256_hex(&png);
        let server = TestServer::spawn(move |hit| {
            if hit.method == "GET" && hit.path.ends_with("/artifacts") {
                return (200, format!(r#"[{{"kind":"screenshot","sha256":"{png_sha}"}}]"#));
            }
            if hit.method == "POST" && hit.path.ends_with("/artifacts") {
                return (201, r#"{"id":"1","kind":"trace"}"#.into());
            }
            (
                200,
                r#"{"created":2,"matched":2,"unmatched":[],"errors":[],"dry_run":false,"match":"external_key_then_title","created_results":[{"index":0,"result_id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","key":"k"},{"index":1,"result_id":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb","key":"k"}]}"#.into(),
            )
        })
        .await;
        let text = std::fs::read_to_string(dir.join("playwright-report.json")).unwrap();
        let cases = parse_playwright_report(&text, &dir).unwrap();
        let report = ingest_cases(
            &reqwest::Client::new(),
            &server.base,
            "token",
            Uuid::nil(),
            &cases,
            &CiContext::default(),
            &opts(false, true),
        )
        .await
        .unwrap();
        assert_eq!(report.uploaded, 1);
        assert_eq!(report.skipped_duplicates, 1);
        assert!(
            report.artifact_errors.is_empty(),
            "{:?}",
            report.artifact_errors
        );

        let hits = server.hits.lock().unwrap();
        let posts: Vec<_> = hits
            .iter()
            .filter(|hit| hit.method == "POST" && hit.path.ends_with("/artifacts"))
            .collect();
        assert_eq!(posts.len(), 1);
        assert!(posts[0]
            .body
            .windows(trace.len())
            .any(|window| window == trace));
        assert!(!posts[0]
            .body
            .windows(png.len())
            .any(|window| window == png.as_slice()));
        let body_text = String::from_utf8_lossy(&posts[0].body);
        assert!(body_text.contains("name=\"kind\""));
        assert!(body_text.contains("trace"));
    }

    #[tokio::test]
    async fn strict_missing_artifact_file_fails() {
        let server = TestServer::spawn(|hit| {
            if hit.method == "GET" {
                return (200, "[]".into());
            }
            (
                200,
                r#"{"created":1,"matched":1,"unmatched":[],"errors":[],"dry_run":false,"match":"external_key_then_title","created_results":[{"index":0,"result_id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","key":"k"}]}"#.into(),
            )
        })
        .await;
        let json = r#"{
          "suites": [{
            "file": "t.spec.ts",
            "specs": [{
              "title": "needs a shot",
              "tests": [{
                "results": [{
                  "status": "failed",
                  "retry": 0,
                  "errors": [{"message": "Error: boom", "stack": "at t.spec.ts:1"}],
                  "attachments": [{
                    "name": "screenshot",
                    "contentType": "image/png",
                    "path": "does-not-exist.png"
                  }]
                }]
              }]
            }]
          }]
        }"#;
        let cases = parse_playwright_report(json, std::path::Path::new("/tmp")).unwrap();
        let err = ingest_cases(
            &reqwest::Client::new(),
            &server.base,
            "token",
            Uuid::nil(),
            &cases,
            &CiContext::default(),
            &opts(false, true),
        )
        .await
        .unwrap_err();
        let strict = err.downcast_ref::<StrictFailure>().unwrap();
        assert!(
            strict.message.contains("artifact not found"),
            "{}",
            strict.message
        );
        assert!(strict.message.contains("does-not-exist.png"));
    }
}
