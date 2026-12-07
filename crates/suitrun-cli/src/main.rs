use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use uuid::Uuid;

mod client;
mod context;
mod ingest;
mod junit;
mod model;
mod playwright;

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
    /// Base URL (or `SUITRUN_URL`). Global so it can follow the subcommand.
    #[arg(long, env = "SUITRUN_URL", global = true)]
    url: Option<String>,
    /// Bearer token (or `SUITRUN_TOKEN`).
    #[arg(long, env = "SUITRUN_TOKEN", global = true)]
    token: Option<String>,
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
}

#[derive(Subcommand, Debug)]
enum AuthCmd {
    /// Create a scoped API token (requires session Bearer from login)
    CreateToken {
        #[arg(long, default_value = "ci")]
        name: String,
        #[arg(long, default_value = "results.write,runs.write")]
        scopes: String,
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
    /// Create a run that includes all project cases (or a named subset later)
    Create {
        #[arg(long)]
        project_id: Uuid,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        build_label: String,
        /// Include every case in the project (default true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        include_all: bool,
    },
    /// Mark a run closed (enqueues triage when the worker is running)
    Close {
        #[arg(long)]
        run_id: Uuid,
    },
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

    let cli = Cli::parse();
    let url = require_flag(cli.url, "--url / SUITRUN_URL")?;
    let token = require_flag(cli.token, "--token / SUITRUN_TOKEN")?;
    let client = ApiClient::new(&url, &token);
    match cli.command {
        Commands::Auth {
            command: AuthCmd::CreateToken { name, scopes },
        } => create_token(&client, &name, &scopes).await?,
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
            command:
                RunsCmd::Create {
                    project_id,
                    name,
                    build_label,
                    include_all,
                },
        } => runs_create(&client, project_id, &name, &build_label, include_all).await?,
        Commands::Runs {
            command: RunsCmd::Close { run_id },
        } => runs_close(&client, run_id).await?,
        Commands::Cases {
            command: CasesCmd::ImportTestrailCsv { project_id, file },
        } => import_testrail_csv(&client, project_id, &file).await?,
        Commands::Recommend {
            project_id,
            files,
            run_id,
        } => recommend(&client, project_id, files, run_id).await?,
    }
    Ok(())
}

fn require_flag(value: Option<String>, name: &str) -> Result<String> {
    value
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {name}"))
}

async fn runs_create(
    client: &ApiClient,
    project_id: Uuid,
    name: &str,
    build_label: &str,
    include_all: bool,
) -> Result<()> {
    let (status, body) = client
        .post_json_text(
            &format!("/api/v1/projects/{project_id}/runs"),
            &serde_json::json!({
                "name": name,
                "build_label": build_label,
                "include_all": include_all,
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

async fn create_token(client: &ApiClient, name: &str, scopes: &str) -> Result<()> {
    let scopes: Vec<String> = scopes
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let (status, body) = client
        .post_json_text(
            "/api/v1/auth/tokens",
            &serde_json::json!({ "name": name, "scopes": scopes }),
            &[],
        )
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
