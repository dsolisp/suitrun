//! Post bulk results and upload per-result artifacts.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use futures::stream::{self, StreamExt};
use serde_json::json;
use suitrun_api_types::{
    ArtifactKind, ArtifactSha, BulkIngestResponse, BulkResults, Page, MAX_ARTIFACT_BYTES,
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::client::ApiClient;
use crate::model::{ArtifactBody, CiContext, ParsedCase, PlannedArtifact};

const UPLOAD_CONCURRENCY: usize = 4;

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
    client: &ApiClient,
    run_id: Uuid,
    cases: &[ParsedCase],
    ctx: &CiContext,
    opts: &IngestOptions,
) -> Result<IngestReport> {
    if cases.is_empty() {
        bail!("no test results to import");
    }
    let payload = BulkResults {
        dry_run: opts.dry_run,
        r#match: "external_key_then_title".into(),
        results: cases.iter().map(|case| case.to_bulk_item(ctx)).collect(),
    };
    let path = format!("/api/v1/runs/{run_id}/results/bulk");
    let headers = opts
        .idempotency_key
        .as_deref()
        .map(|key| vec![("Idempotency-Key", key)])
        .unwrap_or_default();
    let (status, raw_body) = client.post_json_text(&path, &payload, &headers).await?;
    if !status.is_success() {
        bail!("bulk ingest failed ({status}): {raw_body}");
    }

    let response: BulkIngestResponse =
        serde_json::from_str(&raw_body).context("parse bulk response")?;
    if opts.strict {
        let unmatched = response.unmatched.len();
        let errors = response.errors.len();
        if unmatched > 0 || errors > 0 {
            return Err(StrictFailure {
                raw_body,
                message: format!("strict mode: {unmatched} unmatched, {errors} errors"),
            }
            .into());
        }
        if response.quarantine_policy_enabled && response.blocking_failures > 0 {
            return Err(StrictFailure {
                raw_body,
                message: format!(
                    "strict mode: {} blocking failures (quarantine policy on)",
                    response.blocking_failures
                ),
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
    upload_created_artifacts(client, cases, &response, opts.strict, raw_body).await
}

async fn upload_created_artifacts(
    client: &ApiClient,
    cases: &[ParsedCase],
    response: &BulkIngestResponse,
    strict: bool,
    raw_body: String,
) -> Result<IngestReport> {
    if response.created_results.is_empty() {
        let planned: usize = cases.iter().map(|case| case.artifacts.len()).sum();
        let mut artifact_errors = Vec::new();
        if planned > 0 {
            artifact_errors
                .push("bulk response has no created_results; artifact upload skipped".into());
        }
        if strict && !artifact_errors.is_empty() {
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
    }

    type KnownSet = Arc<Mutex<HashSet<(String, String)>>>;

    let mut artifact_errors = Vec::new();
    let mut jobs = Vec::new();
    let mut known_by_result: HashMap<Uuid, KnownSet> = HashMap::new();

    for entry in &response.created_results {
        let Some(case) = cases.get(entry.index as usize) else {
            artifact_errors.push(format!(
                "created_results index {} is out of range",
                entry.index
            ));
            continue;
        };
        if case.artifacts.is_empty() {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) =
            known_by_result.entry(entry.result_id)
        {
            match list_artifact_keys(client, entry.result_id).await {
                Ok(keys) => {
                    slot.insert(Arc::new(Mutex::new(keys)));
                }
                Err(err) => {
                    artifact_errors.push(format!("{}: list artifacts: {err:#}", entry.result_id));
                    continue;
                }
            }
        }
        let known = known_by_result
            .get(&entry.result_id)
            .expect("known set inserted")
            .clone();
        for artifact in &case.artifacts {
            jobs.push((entry.result_id, artifact, known.clone()));
        }
    }

    let outcomes: Vec<Result<Upload, String>> = stream::iter(jobs)
        .map(|(result_id, artifact, known)| {
            let client = client.clone();
            async move {
                upload_planned(&client, result_id, artifact, &known)
                    .await
                    .map_err(|err| format!("{result_id} {}: {err:#}", artifact.filename))
            }
        })
        .buffer_unordered(UPLOAD_CONCURRENCY)
        .collect()
        .await;

    let mut uploaded = 0usize;
    let mut skipped_duplicates = 0usize;
    for outcome in outcomes {
        match outcome {
            Ok(Upload::Stored { .. }) => uploaded += 1,
            Ok(Upload::Duplicate) => skipped_duplicates += 1,
            Err(err) => artifact_errors.push(err),
        }
    }

    if strict && !artifact_errors.is_empty() {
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
    Stored { sha256: String },
    Duplicate,
}

pub fn normalize_kind(raw: &str) -> Result<&'static str> {
    ArtifactKind::parse(raw)
        .map(ArtifactKind::as_str)
        .map_err(|err| anyhow::anyhow!("{err}"))
}

pub async fn upload_artifact_file(
    client: &ApiClient,
    result_id: Uuid,
    kind: &str,
    path: &Path,
    content_type: Option<&str>,
) -> Result<serde_json::Value> {
    let kind = normalize_kind(kind)?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upload.bin")
        .to_string();
    let content_type = content_type
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
        .unwrap_or_else(|| {
            mime_guess::from_path(path)
                .first_or_octet_stream()
                .essence_str()
                .to_string()
        });
    let artifact = PlannedArtifact {
        kind: kind.to_string(),
        filename,
        content_type,
        body: ArtifactBody::Path(path.to_path_buf()),
    };
    let known = Arc::new(Mutex::new(list_artifact_keys(client, result_id).await?));
    match upload_planned(client, result_id, &artifact, &known).await? {
        Upload::Duplicate => Ok(json!({
            "skipped": true,
            "reason": "duplicate",
            "kind": kind,
        })),
        Upload::Stored { sha256 } => Ok(json!({
            "uploaded": true,
            "kind": kind,
            "sha256": sha256,
            "result_id": result_id,
        })),
    }
}

async fn upload_planned(
    client: &ApiClient,
    result_id: Uuid,
    artifact: &PlannedArtifact,
    known: &Arc<Mutex<HashSet<(String, String)>>>,
) -> Result<Upload> {
    let (sha256, part) = artifact_part(artifact).await?;
    {
        let guard = known.lock().expect("known set lock");
        if guard.contains(&(artifact.kind.clone(), sha256.clone())) {
            return Ok(Upload::Duplicate);
        }
    }
    let form = reqwest::multipart::Form::new()
        .text("kind", artifact.kind.clone())
        .part("file", part);
    let path = format!("/api/v1/results/{result_id}/artifacts");
    let (status, body) = client.post_multipart(&path, form).await?;
    if !status.is_success() {
        bail!("upload failed ({status}): {body}");
    }
    known
        .lock()
        .expect("known set lock")
        .insert((artifact.kind.clone(), sha256.clone()));
    Ok(Upload::Stored { sha256 })
}

async fn artifact_part(artifact: &PlannedArtifact) -> Result<(String, reqwest::multipart::Part)> {
    let content_type = sanitize_content_type(&artifact.content_type);
    let (sha256, part) = match &artifact.body {
        ArtifactBody::Bytes(bytes) => {
            if bytes.is_empty() {
                bail!("artifact is empty: {}", artifact.filename);
            }
            if bytes.len() > MAX_ARTIFACT_BYTES {
                bail!("artifact exceeds 64 MiB limit: {}", artifact.filename);
            }
            (
                sha256_hex(bytes),
                reqwest::multipart::Part::bytes(bytes.clone()),
            )
        }
        ArtifactBody::Path(path) => {
            use tokio::io::{AsyncSeekExt, SeekFrom};

            if !path.is_file() {
                bail!("artifact not found: {}", path.display());
            }
            let mut file = tokio::fs::File::open(path)
                .await
                .with_context(|| format!("open {}", path.display()))?;
            let (len, sha256) = hash_file(path, &mut file).await?;
            file.seek(SeekFrom::Start(0))
                .await
                .with_context(|| format!("seek {}", path.display()))?;
            let body = reqwest::Body::wrap_stream(ReaderStream::new(file));
            (
                sha256,
                reqwest::multipart::Part::stream_with_length(body, len),
            )
        }
    };
    let part = part
        .file_name(artifact.filename.clone())
        .mime_str(&content_type)
        .with_context(|| format!("content type {content_type}"))?;
    Ok((sha256, part))
}

async fn hash_file(path: &Path, file: &mut tokio::fs::File) -> Result<(u64, String)> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_ARTIFACT_BYTES as u64 {
            bail!("artifact exceeds 64 MiB limit: {}", path.display());
        }
        hasher.update(&buf[..n]);
    }
    if total == 0 {
        bail!("artifact is empty: {}", path.display());
    }
    Ok((total, hex::encode(hasher.finalize())))
}

fn sanitize_content_type(content_type: &str) -> String {
    if content_type.contains('/') && !content_type.chars().any(|ch| ch.is_whitespace()) {
        content_type.to_string()
    } else {
        "application/octet-stream".into()
    }
}

async fn list_artifact_keys(
    client: &ApiClient,
    result_id: Uuid,
) -> Result<HashSet<(String, String)>> {
    let path = format!("/api/v1/results/{result_id}/artifacts");
    let page: Page<ArtifactSha> = client.get_json(&path).await?;
    Ok(page
        .items
        .into_iter()
        .map(|item| (item.kind, item.sha256))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::junit::parse_junit_xml;
    use crate::playwright::parse_playwright_report;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::time::Duration;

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

    fn test_client(base: &str) -> ApiClient {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        ApiClient::new(base, "token")
    }

    fn opts(dry_run: bool, strict: bool) -> IngestOptions {
        IngestOptions {
            dry_run,
            strict,
            idempotency_key: Some("ci-job-1".into()),
            upload_artifacts: true,
        }
    }

    fn empty_page() -> String {
        r#"{"items":[],"total":0,"limit":50,"offset":0}"#.into()
    }

    fn page_with(kind: &str, sha: &str) -> String {
        format!(
            r#"{{"items":[{{"kind":"{kind}","sha256":"{sha}"}}],"total":1,"limit":50,"offset":0}}"#
        )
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
        let client = test_client(&server.base);
        let report = ingest_cases(
            &client,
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
        let payload: serde_json::Value = serde_json::from_slice(&hits[0].body).unwrap();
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
        let client = test_client(&server.base);
        let err = ingest_cases(
            &client,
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
        let payload: serde_json::Value = serde_json::from_slice(&hits[0].body).unwrap();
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
                return (200, page_with("screenshot", &png_sha));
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
        let client = test_client(&server.base);
        let report = ingest_cases(
            &client,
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
                return (200, empty_page());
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
        let client = test_client(&server.base);
        let err = ingest_cases(
            &client,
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn uploads_three_artifacts_concurrently() {
        let dir = fixtures_dir();
        let png = dir.join("playwright/screenshot.png");
        let zip = dir.join("playwright/trace.zip");
        let inflight = Arc::new(AtomicUsize::new(0));
        let max_inflight = Arc::new(AtomicUsize::new(0));
        let inflight_h = inflight.clone();
        let max_h = max_inflight.clone();
        let server = TestServer::spawn(move |hit| {
            if hit.method == "GET" && hit.path.ends_with("/artifacts") {
                return (200, empty_page());
            }
            if hit.method == "POST" && hit.path.ends_with("/artifacts") {
                let current = inflight_h.fetch_add(1, Ordering::SeqCst) + 1;
                max_h.fetch_max(current, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
                inflight_h.fetch_sub(1, Ordering::SeqCst);
                return (201, r#"{"id":"1","kind":"other"}"#.into());
            }
            (
                200,
                r#"{"created":1,"matched":1,"unmatched":[],"errors":[],"dry_run":false,"match":"external_key_then_title","created_results":[{"index":0,"result_id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","key":"k"}]}"#.into(),
            )
        })
        .await;

        let cases = vec![ParsedCase {
            external_key: "k".into(),
            title: "three uploads".into(),
            status: "failed".into(),
            comment: "boom".into(),
            elapsed_ms: Some(1),
            attempt: Some(1),
            raw_failure: None,
            artifacts: vec![
                PlannedArtifact {
                    kind: "screenshot".into(),
                    filename: "a.png".into(),
                    content_type: "image/png".into(),
                    body: ArtifactBody::Path(png.clone()),
                },
                PlannedArtifact {
                    kind: "trace".into(),
                    filename: "b.zip".into(),
                    content_type: "application/zip".into(),
                    body: ArtifactBody::Path(zip.clone()),
                },
                PlannedArtifact {
                    kind: "other".into(),
                    filename: "c.bin".into(),
                    content_type: "application/octet-stream".into(),
                    body: ArtifactBody::Bytes(b"inline-bytes".to_vec()),
                },
            ],
        }];
        let client = test_client(&server.base);
        let report = ingest_cases(
            &client,
            Uuid::nil(),
            &cases,
            &CiContext::default(),
            &opts(false, true),
        )
        .await
        .unwrap();
        assert_eq!(report.uploaded, 3);
        assert_eq!(report.skipped_duplicates, 0);
        assert!(
            report.artifact_errors.is_empty(),
            "{:?}",
            report.artifact_errors
        );
        let hits = server.hits.lock().unwrap();
        let posts = hits
            .iter()
            .filter(|hit| hit.method == "POST" && hit.path.ends_with("/artifacts"))
            .count();
        assert_eq!(posts, 3);
        assert!(
            max_inflight.load(Ordering::SeqCst) >= 2,
            "expected overlapping uploads, max_inflight={}",
            max_inflight.load(Ordering::SeqCst)
        );
    }
}
