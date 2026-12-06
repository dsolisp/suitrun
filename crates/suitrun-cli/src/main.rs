use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use uuid::Uuid;

mod context;
mod ingest;
mod junit;
mod model;
mod playwright;

use context::ContextFlags;
use ingest::IngestOptions;
use model::CiContext;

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
    ImportJunit(IngestArgs),
    /// Parse a Playwright JSON report and POST bulk results plus artifacts
    ImportPlaywright(IngestArgs),
    /// Upload one file as an artifact on an existing result
    UploadArtifact {
        #[arg(long)]
        url: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        result_id: Uuid,
        /// screenshot, trace, video, log, or other
        #[arg(long)]
        kind: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        content_type: Option<String>,
    },
}

#[derive(Args, Debug)]
struct IngestArgs {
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
            command: ResultsCmd::ImportJunit(args),
        } => run_import(args, ReportKind::Junit).await?,
        Commands::Results {
            command: ResultsCmd::ImportPlaywright(args),
        } => run_import(args, ReportKind::Playwright).await?,
        Commands::Results {
            command:
                ResultsCmd::UploadArtifact {
                    url,
                    token,
                    result_id,
                    kind,
                    file,
                    content_type,
                },
        } => {
            let client = reqwest::Client::new();
            let body = ingest::upload_artifact_file(
                &client,
                &url,
                &token,
                result_id,
                &kind,
                &file,
                content_type.as_deref(),
            )
            .await?;
            println!("{}", serde_json::to_string(&body)?);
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
        .json(&serde_json::json!({ "name": name, "scopes": scopes }))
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

async fn run_import(args: IngestArgs, kind: ReportKind) -> Result<()> {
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
    let client = reqwest::Client::new();
    let outcome = ingest::ingest_cases(
        &client,
        &args.url,
        &args.token,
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
        .json(&serde_json::json!({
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
