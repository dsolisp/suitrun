use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use uuid::Uuid;

mod client;
mod context;
mod ingest;
mod junit;
mod model;
mod playwright;
mod summary;

use client::ApiClient;
use context::ContextFlags;
use ingest::IngestOptions;
use model::CiContext;
use suitrun_api_types::ArtifactKind;

fn parse_artifact_kind(s: &str) -> Result<ArtifactKind, String> {
    ArtifactKind::parse(s).map_err(|e| e.to_string())
}

#[derive(Parser, Debug)]
#[command(name = "suitrun-cli", about = "Suitrun CI helper CLI")]
struct Cli {
    // Clap 4 forbids required globals ("Global arguments cannot be required").
    // Empty default keeps String + global; reject empty after parse.
    #[arg(long, env = "SUITRUN_URL", global = true, default_value = "")]
    url: String,
    #[arg(long, env = "SUITRUN_TOKEN", global = true, default_value = "")]
    token: String,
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
    /// Create / close runs (for CI actions)
    Runs {
        #[command(subcommand)]
        command: RunsCmd,
    },
    /// Case import helpers
    Cases {
        #[command(subcommand)]
        command: CasesCmd,
    },
    /// Shadow-mode PR test selection (report only; never skips tests)
    Recommend {
        #[arg(long)]
        project_id: Uuid,
        /// Changed file path (repeatable). Also reads newline paths from stdin when piped.
        #[arg(long = "file", short = 'f')]
        files: Vec<String>,
        /// Optional completed run for shadow recall (history from this run onward is excluded).
        #[arg(long)]
        run_id: Option<Uuid>,
    },
    /// Triage helpers (gold export for local eval)
    Triage {
        #[command(subcommand)]
        command: TriageCmd,
    },
}

#[derive(Subcommand, Debug)]
enum TriageCmd {
    /// Export human-labeled clusters as gold.jsonl
    ExportGold {
        #[arg(long)]
        project_id: Uuid,
        #[arg(long)]
        out: PathBuf,
        /// Only labels at or after this ISO-8601 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Max lines (server clamps safely).
        #[arg(long)]
        limit: Option<i64>,
    },
}

#[derive(Subcommand, Debug)]
enum AuthCmd {
    /// Create a scoped API token (requires session Bearer from login)
    CreateToken {
        #[arg(long, default_value = "ci")]
        name: String,
        #[arg(long, default_value = "results.write,runs.write")]
        scopes: String,
        /// Optional project bind; token is rejected on other projects' routes.
        #[arg(long)]
        project_id: Option<Uuid>,
    },
}

#[derive(Subcommand, Debug)]
enum ResultsCmd {
    /// Parse a JUnit XML file and POST bulk results
    ImportJunit(IngestArgs),
    /// Parse a Playwright JSON report and POST bulk results plus artifacts
    ImportPlaywright(IngestArgs),
    /// Upload one file as an artifact on an existing result
    UploadArtifact {
        #[arg(long)]
        result_id: Uuid,
        #[arg(long, value_parser = parse_artifact_kind)]
        kind: ArtifactKind,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        content_type: Option<String>,
    },
}

#[derive(Args, Debug)]
struct IngestArgs {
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
    /// Do not upload files referenced by the report.
    #[arg(long, default_value_t = false)]
    no_artifacts: bool,
    #[command(flatten)]
    context: ContextArgs,
}

#[derive(Args, Debug)]
struct ContextArgs {
    /// Commit under test. Defaults to GITHUB_SHA, CI_COMMIT_SHA, then GIT_COMMIT.
    #[arg(long)]
    commit_sha: Option<String>,
    /// Branch or ref. Defaults to GITHUB_REF_NAME, CI_COMMIT_REF_NAME, then GIT_BRANCH.
    /// A refs/heads/ or refs/tags/ prefix is removed.
    #[arg(long)]
    branch: Option<String>,
    /// Environment name. Defaults to SUITRUN_ENV, GITHUB_ENVIRONMENT, then CI_ENVIRONMENT_NAME.
    #[arg(long)]
    env: Option<String>,
    /// Job attempt (1 = first run). Defaults to GITHUB_RUN_ATTEMPT.
    /// A per-test retry in the report overrides this.
    #[arg(long)]
    attempt: Option<i32>,
}

impl ContextArgs {
    fn flags(&self) -> ContextFlags {
        ContextFlags {
            commit_sha: self.commit_sha.clone(),
            branch: self.branch.clone(),
            env_name: self.env.clone(),
            attempt: self.attempt,
        }
    }
}

#[derive(Subcommand, Debug)]
enum RunsCmd {
    /// Create a run that includes every case in the project
    Create {
        #[arg(long)]
        project_id: Uuid,
        #[arg(long)]
        name: String,
    },
    /// Mark a run closed (enqueues triage when the worker is running)
    Close {
        #[arg(long)]
        run_id: Uuid,
    },
    /// Diff head run against a base run (newly failing / fixed / still failing)
    Compare {
        #[arg(long)]
        run_id: Uuid,
        #[arg(long)]
        base: Uuid,
        /// Exit 1 when newly_failing is non-empty (ignores flaky/quarantined rows)
        #[arg(long, default_value_t = false)]
        fail_on_new_failures: bool,
    },
    /// Print a run summary (markdown for PR comments)
    Summary {
        #[arg(long)]
        run_id: Uuid,
        #[arg(long, value_enum, default_value_t = SummaryFormat::Markdown)]
        format: SummaryFormat,
        /// Optional base run for newly-failing section
        #[arg(long)]
        base: Option<Uuid>,
        /// Closed runs with failures: poll for clusters up to this many seconds (0 = fetch once, no poll). Closed runs with zero failures skip waiting. Open runs mark triage pending without sleeping.
        #[arg(long, default_value_t = 10)]
        wait_clusters_secs: u64,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SummaryFormat {
    Markdown,
}

#[derive(Subcommand, Debug)]
enum CasesCmd {
    /// Upload a TestRail CSV to the Suitrun import API
    ImportTestrailCsv {
        #[arg(long)]
        project_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
}

enum ReportKind {
    Junit,
    Playwright,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // reqwest uses rustls-*-no-provider; install aws-lc-rs once for this process.
    // Err means a provider is already installed — fine either way.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let cli = Cli::parse();
    if cli.url.is_empty() || cli.token.is_empty() {
        bail!("--url / SUITRUN_URL and --token / SUITRUN_TOKEN are required");
    }
    let client = ApiClient::new(&cli.url, &cli.token);
    match cli.command {
        Commands::Auth {
            command:
                AuthCmd::CreateToken {
                    name,
                    scopes,
                    project_id,
                },
        } => create_token(&client, &name, &scopes, project_id).await?,
        Commands::Results {
            command: ResultsCmd::ImportJunit(args),
        } => run_import(&client, args, ReportKind::Junit).await?,
        Commands::Results {
            command: ResultsCmd::ImportPlaywright(args),
        } => run_import(&client, args, ReportKind::Playwright).await?,
        Commands::Results {
            command:
                ResultsCmd::UploadArtifact {
                    result_id,
                    kind,
                    file,
                    content_type,
                },
        } => {
            let body = ingest::upload_artifact_file(
                &client,
                result_id,
                kind.as_str(),
                &file,
                content_type.as_deref(),
            )
            .await?;
            println!("{}", serde_json::to_string(&body)?);
        }
        Commands::Runs {
            command: RunsCmd::Create { project_id, name },
        } => runs_create(&client, project_id, &name).await?,
        Commands::Runs {
            command: RunsCmd::Close { run_id },
        } => runs_close(&client, run_id).await?,
        Commands::Runs {
            command:
                RunsCmd::Compare {
                    run_id,
                    base,
                    fail_on_new_failures,
                },
        } => runs_compare(&client, run_id, base, fail_on_new_failures).await?,
        Commands::Runs {
            command:
                RunsCmd::Summary {
                    run_id,
                    format,
                    base,
                    wait_clusters_secs,
                },
        } => runs_summary(&client, &cli.url, run_id, format, base, wait_clusters_secs).await?,
        Commands::Cases {
            command: CasesCmd::ImportTestrailCsv { project_id, file },
        } => import_testrail_csv(&client, project_id, &file).await?,
        Commands::Recommend {
            project_id,
            files,
            run_id,
        } => recommend(&client, project_id, files, run_id).await?,
        Commands::Triage {
            command:
                TriageCmd::ExportGold {
                    project_id,
                    out,
                    since,
                    limit,
                },
        } => triage_export_gold(&client, project_id, &out, since.as_deref(), limit).await?,
    }
    Ok(())
}

fn encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn triage_export_gold(
    client: &ApiClient,
    project_id: Uuid,
    out: &Path,
    since: Option<&str>,
    limit: Option<i64>,
) -> Result<()> {
    let mut path = format!("/api/v1/projects/{project_id}/triage/gold.jsonl");
    let mut qs = Vec::new();
    if let Some(s) = since.filter(|s| !s.is_empty()) {
        qs.push(format!("since={}", encode_query_component(s)));
    }
    if let Some(n) = limit {
        qs.push(format!("limit={n}"));
    }
    if !qs.is_empty() {
        path.push('?');
        path.push_str(&qs.join("&"));
    }
    let (status, body) = client
        .get_text(&path)
        .await
        .context("GET /projects/.../triage/gold.jsonl")?;
    if !status.is_success() {
        bail!("export-gold failed ({status}): {body}");
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir {}", parent.display()))?;
        }
    }
    std::fs::write(out, body.as_bytes()).with_context(|| format!("write {}", out.display()))?;
    eprintln!("wrote {} bytes to {}", body.len(), out.display());
    Ok(())
}

async fn runs_create(client: &ApiClient, project_id: Uuid, name: &str) -> Result<()> {
    let (status, body) = client
        .post_json_text(
            &format!("/api/v1/projects/{project_id}/runs"),
            &serde_json::json!({
                "name": name,
                "include_all": true,
            }),
            &[],
        )
        .await
        .context("POST /projects/.../runs")?;
    if !status.is_success() {
        bail!("create run failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

async fn runs_close(client: &ApiClient, run_id: Uuid) -> Result<()> {
    let (status, body) = client
        .put_json_text(
            &format!("/api/v1/runs/{run_id}"),
            &serde_json::json!({ "status": "closed" }),
            &[],
        )
        .await
        .context("PUT /runs/...")?;
    if !status.is_success() {
        bail!("close run failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

async fn fetch_all_compare(
    client: &ApiClient,
    run_id: Uuid,
    base: Uuid,
) -> Result<suitrun_api_types::RunCompare> {
    const PAGE: i64 = 200;
    summary::fetch_all_pages(PAGE, |offset| async move {
        client
            .get_json(&format!(
                "/api/v1/runs/{run_id}/compare?base={base}&limit={PAGE}&offset={offset}"
            ))
            .await
            .context("GET /runs/.../compare")
    })
    .await
}

async fn runs_compare(
    client: &ApiClient,
    run_id: Uuid,
    base: Uuid,
    fail_on_new_failures: bool,
) -> Result<()> {
    let cmp = fetch_all_compare(client, run_id, base).await?;
    print!("{}", summary::render_compare_text(&cmp));
    summary::compare_exit(&cmp, fail_on_new_failures)?;
    Ok(())
}

#[derive(Debug, serde::Deserialize)]
struct RunStatusBrief {
    status: String,
}

async fn runs_summary(
    client: &ApiClient,
    base_url: &str,
    run_id: Uuid,
    format: SummaryFormat,
    base: Option<Uuid>,
    wait_clusters_secs: u64,
) -> Result<()> {
    let SummaryFormat::Markdown = format;
    let summary: suitrun_api_types::RunReportSummary = client
        .get_json(&format!("/api/v1/runs/{run_id}/reports/summary"))
        .await
        .context("GET /runs/.../reports/summary")?;
    let compare = match base {
        Some(base) => Some(fetch_all_compare(client, run_id, base).await?),
        None => None,
    };

    let fail_count = summary::status_count(&summary.by_status, "failed")
        + summary::status_count(&summary.by_status, "quarantined");
    let run_closed = if fail_count > 0 {
        let run: RunStatusBrief = client
            .get_json(&format!("/api/v1/runs/{run_id}"))
            .await
            .context("GET /runs/...")?;
        run.status == "closed"
    } else {
        true
    };
    let (clusters, triage_pending) = summary::resolve_clusters(
        fail_count,
        run_closed,
        wait_clusters_secs,
        || async {
            let page: suitrun_api_types::Page<suitrun_api_types::ClusterBrief> = client
                .get_json(&format!("/api/v1/runs/{run_id}/clusters?limit=5"))
                .await
                .context("GET /runs/.../clusters")?;
            Ok::<_, anyhow::Error>(page.items)
        },
        |d| tokio::time::sleep(d),
        std::time::Instant::now,
    )
    .await?;

    let run_url = format!("{}/runs/{}", base_url.trim_end_matches('/'), run_id);
    print!(
        "{}",
        summary::render_markdown(
            &summary,
            &run_url,
            compare.as_ref(),
            &clusters,
            triage_pending,
        )
    );
    Ok(())
}

async fn recommend(
    client: &ApiClient,
    project_id: Uuid,
    mut files: Vec<String>,
    run_id: Option<Uuid>,
) -> Result<()> {
    use std::io::{IsTerminal, Read};
    if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        for line in buf.lines() {
            let t = line.trim();
            if !t.is_empty() {
                files.push(t.to_owned());
            }
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        bail!("provide --file paths and/or pipe `git diff --name-only` on stdin");
    }
    let body = serde_json::json!({
        "changed_files": files,
        "run_id": run_id,
    });
    let (status, text) = client
        .post_json_text(
            &format!("/api/v1/projects/{project_id}/recommend"),
            &body,
            &[],
        )
        .await
        .context("POST /projects/.../recommend")?;
    if !status.is_success() {
        bail!("recommend failed ({status}): {text}");
    }
    println!("{text}");
    Ok(())
}

async fn create_token(
    client: &ApiClient,
    name: &str,
    scopes: &str,
    project_id: Option<Uuid>,
) -> Result<()> {
    let scopes: Vec<String> = scopes
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let body = serde_json::json!({
        "name": name,
        "scopes": scopes,
        "project_id": project_id,
    });
    let (status, body) = client
        .post_json_text("/api/v1/auth/tokens", &body, &[])
        .await
        .context("POST /auth/tokens")?;
    if !status.is_success() {
        bail!("create token failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}

async fn run_import(client: &ApiClient, args: IngestArgs, kind: ReportKind) -> Result<()> {
    let ctx: CiContext = context::resolve_context_from_env(&args.context.flags())?;
    let text = std::fs::read_to_string(&args.file)
        .with_context(|| format!("read {}", args.file.display()))?;
    let cases = match kind {
        ReportKind::Junit => junit::parse_junit_xml(&text)?,
        ReportKind::Playwright => {
            let dir = args.file.parent().unwrap_or_else(|| Path::new(""));
            playwright::parse_playwright_report(&text, dir)?
        }
    };
    if cases.is_empty() {
        match kind {
            ReportKind::Junit => bail!("no testcases found in {}", args.file.display()),
            ReportKind::Playwright => bail!("no test results found in {}", args.file.display()),
        }
    }
    let outcome = ingest::ingest_cases(
        client,
        args.run_id,
        &cases,
        &ctx,
        &IngestOptions {
            dry_run: args.dry_run,
            strict: args.strict,
            idempotency_key: args.idempotency_key,
            upload_artifacts: !args.no_artifacts,
        },
    )
    .await;
    match outcome {
        Ok(report) => {
            println!("{}", report.raw_body);
            if report.uploaded > 0 || report.skipped_duplicates > 0 {
                eprintln!(
                    "artifacts: uploaded {}, skipped {} already stored",
                    report.uploaded, report.skipped_duplicates
                );
            }
            for err in &report.artifact_errors {
                eprintln!("warning: artifact: {err}");
            }
            Ok(())
        }
        Err(err) => {
            if let Some(strict) = err.downcast_ref::<ingest::StrictFailure>() {
                println!("{}", strict.raw_body);
            }
            Err(err)
        }
    }
}

async fn import_testrail_csv(client: &ApiClient, project_id: Uuid, file: &PathBuf) -> Result<()> {
    let content =
        std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    let (status, body) = client
        .post_json_text(
            "/api/v1/imports/testrail-csv",
            &serde_json::json!({
                "project_id": project_id,
                "content": content
            }),
            &[],
        )
        .await
        .context("POST testrail csv import")?;
    if !status.is_success() {
        bail!("import failed ({status}): {body}");
    }
    println!("{body}");
    Ok(())
}
