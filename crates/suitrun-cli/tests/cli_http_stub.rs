//! Integration tests: run the built `suitrun-cli` binary against a tiny TCP HTTP stub.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const HEAD: &str = "11111111-1111-1111-1111-111111111111";
const BASE: &str = "22222222-2222-2222-2222-222222222222";
const OPEN_RUN: &str = "33333333-3333-3333-3333-333333333333";
const PASS_RUN: &str = "44444444-4444-4444-4444-444444444444";

fn compare_item(i: usize) -> String {
    format!(
        r#"{{"bucket":"newly_failing","case_id":"00000000-0000-0000-0000-{:012x}","external_key":"k{i}","title":"t{i}","head_status":"failed","base_status":"passed","flaky_or_quarantined":false}}"#,
        i
    )
}

fn compare_body(offset: i64, limit: i64, total: i64) -> String {
    let start = offset.max(0) as usize;
    let end = ((offset + limit).max(0) as usize).min(total as usize);
    let items: Vec<String> = (start..end).map(compare_item).collect();
    format!(
        r#"{{"head_run_id":"{HEAD}","base_run_id":"{BASE}","items":[{}],"total":{total},"limit":{limit},"offset":{offset}}}"#,
        items.join(",")
    )
}

fn read_http_request(stream: &mut impl Read) -> (String, HashMap<String, String>, String) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let header_end = pos + 4;
            let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_len = headers
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let end = (header_end + content_len).min(buf.len());
            let body = String::from_utf8_lossy(&buf[header_end..end]).into_owned();
            let request_line = headers.lines().next().unwrap_or("");
            let mut parts = request_line.split_whitespace();
            let _method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("").to_string();
            let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
            let mut params = HashMap::new();
            for pair in query.split('&').filter(|s| !s.is_empty()) {
                if let Some((k, v)) = pair.split_once('=') {
                    params.insert(k.to_string(), v.to_string());
                }
            }
            return (target, params, body);
        }
        if buf.len() > 64 * 1024 {
            break;
        }
    }
    (String::new(), HashMap::new(), String::new())
}

fn write_json(stream: &mut impl Write, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn spawn_stub(paths: Arc<Mutex<Vec<String>>>) -> String {
    spawn_stub_with_bodies(paths, Arc::new(Mutex::new(Vec::new())))
}

fn spawn_stub_with_bodies(
    paths: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let (target, params, body) = read_http_request(&mut stream);
            paths.lock().unwrap().push(target.clone());
            bodies.lock().unwrap().push(body);
            let path = target.split('?').next().unwrap_or(target.as_str());

            if path.contains("/compare") {
                let offset: i64 = params
                    .get("offset")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let limit: i64 = params
                    .get("limit")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(200);
                write_json(&mut stream, &compare_body(offset, limit, 201));
            } else if path.ends_with("/reports/summary") {
                let run = path.split('/').nth(4).unwrap_or("");
                let body = if run == OPEN_RUN {
                    format!(
                        r#"{{"run_id":"{OPEN_RUN}","total":2,"by_status":{{"passed":1,"failed":1,"quarantined":0}}}}"#
                    )
                } else {
                    format!(
                        r#"{{"run_id":"{PASS_RUN}","total":3,"by_status":{{"passed":3,"failed":0,"quarantined":0}}}}"#
                    )
                };
                write_json(&mut stream, &body);
            } else if path.ends_with("/clusters") {
                write_json(
                    &mut stream,
                    r#"{"items":[],"total":0,"limit":5,"offset":0}"#,
                );
            } else if path.ends_with("/triage/gold.jsonl") {
                if params.get("limit").map(String::as_str) == Some("403") {
                    let body = r#"{"detail":"forbidden"}"#;
                    let resp = format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if params.get("since").map(String::as_str) == Some("EMPTY") {
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let line = r#"{"id":"g1","cluster_key":"sig","raw_failure":{"type":"Error","message":"x"},"label":"flaky","mock_label":"flaky"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{line}\n",
                        line.len() + 1
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            } else if path.ends_with("/recommend") {
                write_json(&mut stream, r#"{"recommendations":[],"risk_notes":[]}"#);
            } else if path.starts_with("/api/v1/runs/") && path.matches('/').count() == 4 {
                // GET /api/v1/runs/{id}
                write_json(&mut stream, r#"{"status":"open"}"#);
            } else {
                write_json(&mut stream, "{}");
            }
        }
    });
    format!("http://{addr}")
}

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_suitrun-cli"));
    cmd.env("RUST_LOG", "error");
    cmd
}

#[test]
fn compare_paginates_and_fail_on_new_failures_exit_codes() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub(paths.clone());

    let out = cli()
        .args([
            "--url", &url, "--token", "t", "runs", "compare", "--run-id", HEAD, "--base", BASE,
        ])
        .output()
        .expect("run compare");
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let logged = paths.lock().unwrap().clone();
    assert!(logged.iter().any(|p| p.contains("offset=0")), "{logged:?}");
    assert!(
        logged.iter().any(|p| p.contains("offset=200")),
        "must request second page: {logged:?}"
    );

    paths.lock().unwrap().clear();
    let fail = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "runs",
            "compare",
            "--run-id",
            HEAD,
            "--base",
            BASE,
            "--fail-on-new-failures",
        ])
        .output()
        .expect("run compare fail");
    assert!(
        !fail.status.success(),
        "expected non-zero with --fail-on-new-failures; stdout={} stderr={}",
        String::from_utf8_lossy(&fail.stdout),
        String::from_utf8_lossy(&fail.stderr)
    );
}

#[test]
fn summary_open_failures_pending_and_closed_zero_skips_wait() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub(paths.clone());

    let open = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "runs",
            "summary",
            "--run-id",
            OPEN_RUN,
            "--format",
            "markdown",
            "--wait-clusters-secs",
            "10",
        ])
        .output()
        .expect("summary open");
    assert!(
        open.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&open.stderr)
    );
    let md = String::from_utf8_lossy(&open.stdout);
    assert!(
        md.contains("Triage still running"),
        "open+failures should be pending: {md}"
    );
    let logged = paths.lock().unwrap().clone();
    assert!(
        logged
            .iter()
            .any(|p| p.contains(&format!("/runs/{OPEN_RUN}"))
                && !p.contains("reports")
                && !p.contains("clusters")),
        "must fetch run status: {logged:?}"
    );
    assert!(
        !logged.iter().any(|p| p.contains("/clusters")),
        "open run must not poll clusters: {logged:?}"
    );

    paths.lock().unwrap().clear();
    let closed_ok = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "runs",
            "summary",
            "--run-id",
            PASS_RUN,
            "--format",
            "markdown",
            "--wait-clusters-secs",
            "10",
        ])
        .output()
        .expect("summary pass");
    assert!(
        closed_ok.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&closed_ok.stderr)
    );
    let md = String::from_utf8_lossy(&closed_ok.stdout);
    assert!(
        !md.contains("Triage still running"),
        "zero failures must not be pending: {md}"
    );
    let logged = paths.lock().unwrap().clone();
    assert!(
        logged.iter().any(|p| p.contains("/reports/summary")),
        "{logged:?}"
    );
    assert!(
        !logged.iter().any(|p| {
            let path = p.split('?').next().unwrap_or(p);
            path.ends_with(&format!("/runs/{PASS_RUN}"))
        }),
        "zero failures must not GET run status: {logged:?}"
    );
    assert!(
        !logged.iter().any(|p| p.contains("/clusters")),
        "zero failures must not wait on clusters: {logged:?}"
    );
}

#[test]
fn triage_export_gold_writes_file_and_passes_query() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub(paths.clone());
    let out =
        std::env::temp_dir().join(format!("suitrun-gold-export-{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let project = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let since = "2026-01-01T00:00:00Z";

    let out_s = out.to_string_lossy().to_string();
    let run = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "triage",
            "export-gold",
            "--project-id",
            project,
            "--out",
            &out_s,
            "--since",
            since,
            "--limit",
            "25",
        ])
        .output()
        .expect("export-gold");
    assert!(
        run.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let body = std::fs::read_to_string(&out).expect("read gold");
    assert!(body.contains("\"cluster_key\":\"sig\""), "{body}");
    let logged = paths.lock().unwrap().clone();
    let hit = logged
        .iter()
        .find(|p| p.contains("/triage/gold.jsonl"))
        .expect("gold request");
    assert!(
        hit.contains(&format!("/projects/{project}/triage/gold.jsonl")),
        "{hit}"
    );
    assert!(hit.contains("limit=25"), "{hit}");
    assert!(
        hit.contains("since=2026-01-01T00%3A00%3A00Z"),
        "since must be percent-encoded by reqwest: {hit}"
    );
    let _ = std::fs::remove_file(&out);
}

#[test]
fn triage_export_gold_empty_200_writes_empty_file() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub(paths.clone());
    let out = std::env::temp_dir().join(format!("suitrun-gold-empty-{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let out_s = out.to_string_lossy().to_string();
    let run = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "triage",
            "export-gold",
            "--project-id",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "--out",
            &out_s,
            "--since",
            "EMPTY",
        ])
        .output()
        .expect("export-gold empty");
    assert!(
        run.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let body = std::fs::read_to_string(&out).expect("read empty gold");
    assert_eq!(body, "");
    let _ = std::fs::remove_file(&out);
}

#[test]
fn triage_export_gold_non_2xx_exits_nonzero() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub(paths.clone());
    let out = std::env::temp_dir().join(format!("suitrun-gold-err-{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let out_s = out.to_string_lossy().to_string();
    let run = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "triage",
            "export-gold",
            "--project-id",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "--out",
            &out_s,
            "--limit",
            "403",
        ])
        .output()
        .expect("export-gold 403");
    assert!(
        !run.status.success(),
        "expected failure; stdout={} stderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        err.contains("403") || String::from_utf8_lossy(&run.stdout).contains("403"),
        "stdout={} stderr={err}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(!out.exists(), "non-2xx must not create the output file");
}

#[test]
fn recommend_sends_diff_summary_in_json_body() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let url = spawn_stub_with_bodies(paths.clone(), bodies.clone());
    let project = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let run = cli()
        .args([
            "--url",
            &url,
            "--token",
            "t",
            "recommend",
            "--project-id",
            project,
            "--file",
            "src/auth/LoginPage.tsx",
            "--diff-summary",
            "checkout payment gateway",
        ])
        .output()
        .expect("recommend");
    assert!(
        run.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let logged = paths.lock().unwrap().clone();
    assert!(
        logged
            .iter()
            .any(|p| p.contains(&format!("/projects/{project}/recommend"))),
        "{logged:?}"
    );
    let bodies = bodies.lock().unwrap().clone();
    let hit = bodies
        .iter()
        .find(|b| b.contains("diff_summary"))
        .expect("recommend body");
    assert!(
        hit.contains("\"diff_summary\":\"checkout payment gateway\""),
        "{hit}"
    );
    assert!(hit.contains("LoginPage.tsx"), "{hit}");
}
