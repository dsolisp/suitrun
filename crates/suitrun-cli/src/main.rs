use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::json;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(name = "suitrun-cli", about = "Suitrun CI helper CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Auth helpers
    Auth {
        #[command(subcommand)]
        command: AuthCmd,
    },
    /// Result ingest helpers
    Results {
        #[command(subcommand)]
        command: ResultsCmd,
    },
    /// Case import helpers
    Cases {
        #[command(subcommand)]
        command: CasesCmd,
    },
}

#[derive(Subcommand, Debug)]
enum AuthCmd {
    /// Create a scoped API token (requires session Bearer from login)
    CreateToken {
        #[arg(long)]
        url: String,
        #[arg(long)]
        token: String,
        #[arg(long, default_value = "ci")]
        name: String,
        #[arg(long, default_value = "results.write,runs.write")]
        scopes: String,
    },
}

#[derive(Subcommand, Debug)]
enum ResultsCmd {
    /// Parse a JUnit XML file and POST bulk results
    ImportJunit {
        #[arg(long)]
        url: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        run_id: Uuid,
        #[arg(long)]
        file: PathBuf,
        #[arg(long, default_value_t = false)]
        dry_run: bool,
        #[arg(long, default_value_t = false)]
        strict: bool,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum CasesCmd {
    /// Upload a TestRail CSV to the Suitrun import API
    ImportTestrailCsv {
        #[arg(long)]
        url: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        project_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Auth {
            command:
                AuthCmd::CreateToken {
                    url,
                    token,
                    name,
                    scopes,
                },
        } => create_token(&url, &token, &name, &scopes).await?,
        Commands::Results {
            command:
                ResultsCmd::ImportJunit {
                    url,
                    token,
                    run_id,
                    file,
                    dry_run,
                    strict,
                    idempotency_key,
                },
        } => {
            import_junit(
                &url,
                &token,
                run_id,
                &file,
                dry_run,
                strict,
                idempotency_key.as_deref(),
            )
            .await?
        }
        Commands::Cases {
            command:
                CasesCmd::ImportTestrailCsv {
                    url,
                    token,
                    project_id,
                    file,
                },
        } => import_testrail_csv(&url, &token, project_id, &file).await?,
    }
    Ok(())
}

async fn create_token(base_url: &str, token: &str, name: &str, scopes: &str) -> Result<()> {
    let scopes: Vec<String> = scopes
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let client = reqwest::Client::new();
    let endpoint = format!("{}/api/v1/auth/tokens", base_url.trim_end_matches('/'));
    let resp = client
        .post(&endpoint)
        .bearer_auth(token)
        .json(&json!({ "name": name, "scopes": scopes }))
        .send()
        .await
        .context("POST /auth/tokens")?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("create token failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

async fn import_junit(
    base_url: &str,
    token: &str,
    run_id: Uuid,
    file: &PathBuf,
    dry_run: bool,
    strict: bool,
    idempotency_key: Option<&str>,
) -> Result<()> {
    let xml =
        std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    let results = parse_junit_xml(&xml)?;
    if results.is_empty() {
        bail!("no testcases found in {}", file.display());
    }

    let client = reqwest::Client::new();
    let endpoint = format!(
        "{}/api/v1/runs/{}/results/bulk",
        base_url.trim_end_matches('/'),
        run_id
    );
    let mut req = client
        .post(&endpoint)
        .bearer_auth(token)
        .json(&json!({
            "dry_run": dry_run,
            "match": "external_key_then_title",
            "results": results
        }));
    if let Some(key) = idempotency_key {
        req = req.header("Idempotency-Key", key);
    }
    let resp = req.send().await.context("POST bulk results")?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("bulk ingest failed ({status}): {body}");
    }
    println!("{body}");

    if strict {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).context("parse bulk response")?;
        let unmatched = parsed
            .get("unmatched")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let errors = parsed
            .get("errors")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        if unmatched > 0 || errors > 0 {
            bail!("strict mode: {unmatched} unmatched, {errors} errors");
        }
    }
    Ok(())
}

async fn import_testrail_csv(
    base_url: &str,
    token: &str,
    project_id: Uuid,
    file: &PathBuf,
) -> Result<()> {
    let content =
        std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    let client = reqwest::Client::new();
    let endpoint = format!(
        "{}/api/v1/imports/testrail-csv",
        base_url.trim_end_matches('/')
    );
    let resp = client
        .post(&endpoint)
        .bearer_auth(token)
        .json(&json!({
            "project_id": project_id,
            "content": content
        }))
        .send()
        .await
        .context("POST testrail csv import")?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("import failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

fn push_result(
    results: &mut Vec<serde_json::Value>,
    name: Option<String>,
    classname: Option<String>,
    status: &str,
    comment: &str,
    elapsed_ms: Option<i32>,
) {
    let Some(name) = name else {
        return;
    };
    let key = match &classname {
        Some(cls) if !cls.is_empty() => format!("{cls}.{name}"),
        _ => name.clone(),
    };
    let status = match status {
        "skipped" => "blocked",
        other => other,
    };
    results.push(json!({
        "case_external_key": key,
        "case_title": name,
        "status": status,
        "comment": comment,
        "elapsed_ms": elapsed_ms,
    }));
}

/// Minimal JUnit XML parser: maps `<testcase>` to bulk result items.
fn parse_junit_xml(xml: &str) -> Result<Vec<serde_json::Value>> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut results = Vec::new();
    let mut buf = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_classname: Option<String> = None;
    let mut current_time_ms: Option<i32> = None;
    let mut status = String::from("passed");
    let mut comment = String::new();
    let mut in_failure = false;
    let mut in_error = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match tag.as_str() {
                    "testcase" => {
                        status = "passed".into();
                        comment.clear();
                        current_name = None;
                        current_classname = None;
                        current_time_ms = None;
                        for attr in e.attributes().flatten() {
                            let val = String::from_utf8_lossy(&attr.value).to_string();
                            match attr.key.as_ref() {
                                b"name" => current_name = Some(val),
                                b"classname" => current_classname = Some(val),
                                b"time" => {
                                    if let Ok(secs) = val.parse::<f64>() {
                                        current_time_ms = Some((secs * 1000.0) as i32);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "failure" => {
                        in_failure = true;
                        status = "failed".into();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"message" {
                                comment = String::from_utf8_lossy(&attr.value).to_string();
                            }
                        }
                    }
                    "error" => {
                        in_error = true;
                        status = "failed".into();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"message" {
                                comment = String::from_utf8_lossy(&attr.value).to_string();
                            }
                        }
                    }
                    "skipped" => {
                        status = "skipped".into();
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "testcase" {
                    let mut name = None;
                    let mut classname = None;
                    let mut time_ms = None;
                    for attr in e.attributes().flatten() {
                        let val = String::from_utf8_lossy(&attr.value).to_string();
                        match attr.key.as_ref() {
                            b"name" => name = Some(val),
                            b"classname" => classname = Some(val),
                            b"time" => {
                                if let Ok(secs) = val.parse::<f64>() {
                                    time_ms = Some((secs * 1000.0) as i32);
                                }
                            }
                            _ => {}
                        }
                    }
                    push_result(&mut results, name, classname, "passed", "", time_ms);
                } else if tag == "skipped" {
                    status = "skipped".into();
                } else if tag == "failure" || tag == "error" {
                    status = "failed".into();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"message" {
                            comment = String::from_utf8_lossy(&attr.value).to_string();
                        }
                    }
                }
            }
            Ok(Event::Text(t)) => {
                if in_failure || in_error {
                    let text = t.unescape().unwrap_or_default();
                    if !comment.is_empty() {
                        comment.push('\n');
                    }
                    comment.push_str(&text);
                }
            }
            Ok(Event::End(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match tag.as_str() {
                    "failure" => in_failure = false,
                    "error" => in_error = false,
                    "testcase" => {
                        push_result(
                            &mut results,
                            current_name.take(),
                            current_classname.take(),
                            &status,
                            &comment,
                            current_time_ms,
                        );
                        status = "passed".into();
                        comment.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("invalid JUnit XML: {e}"),
            _ => {}
        }
        buf.clear();
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_junit_with_title_and_key() {
        let xml = r#"<?xml version="1.0"?>
        <testsuite>
          <testcase classname="SR" name="1001 login" time="0.5"/>
          <testcase name="Verify behavior for scenario 2" time="0.1">
            <failure message="boom"/>
          </testcase>
        </testsuite>"#;
        let results = parse_junit_xml(xml).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["case_external_key"], "SR.1001 login");
        assert_eq!(results[0]["case_title"], "1001 login");
        assert_eq!(results[1]["status"], "failed");
        assert_eq!(results[1]["case_title"], "Verify behavior for scenario 2");
    }
}
