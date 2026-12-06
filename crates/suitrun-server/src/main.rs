use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use axum::Router;
use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use tower_http::{
    cors::{Any, CorsLayer},
    services::ServeDir,
    trace::TraceLayer,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use suitrun::{api, auth, config::Config, jobs, openapi, state::AppState};

#[derive(Parser, Debug)]
#[command(name = "suitrun", about = "Suitrun test management server")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run database migrations
    Migrate,
    /// Start the HTTP API server
    Serve,
    /// Poll and process background jobs
    Worker {
        #[arg(long, default_value_t = 5)]
        interval_secs: u64,
    },
    /// Write OpenAPI JSON to stdout or --out path
    Openapi {
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,suitrun=debug,tower_http=info")),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cli = Cli::parse();
    let config = Config::from_env();

    match cli.command {
        Commands::Migrate => {
            let pool = connect_pool(&config).await?;
            sqlx::migrate!("./migrations")
                .run(&pool)
                .await
                .context("migration failed")?;
            tracing::info!("migrations applied");
        }
        Commands::Serve => {
            run_serve(config).await?;
        }
        Commands::Worker { interval_secs } => {
            run_worker(config, interval_secs).await?;
        }
        Commands::Openapi { out } => {
            let json = openapi::openapi_json();
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, json)?;
                tracing::info!(path = %path.display(), "wrote OpenAPI spec");
            } else {
                println!("{json}");
            }
        }
    }

    Ok(())
}

async fn connect_pool(config: &Config) -> anyhow::Result<sqlx::PgPool> {
    PgPoolOptions::new()
        .max_connections(20)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&config.database_url)
        .await
        .context("failed to connect to postgres")
}

async fn run_serve(config: Config) -> anyhow::Result<()> {
    tokio::fs::create_dir_all(&config.attachment_dir)
        .await
        .context("create attachment dir")?;

    let pool = connect_pool(&config).await?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("migration failed")?;

    let state = AppState::new(pool, config.clone());
    auth::bootstrap_admin(&state)
        .await
        .context("bootstrap admin")?;

    let mut app = Router::new()
        .nest("/api/v1", api::router())
        .merge(openapi::swagger_router())
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    if let Some(ref web_dist) = config.web_dist {
        if web_dist.exists() {
            tracing::info!(path = %web_dist.display(), "serving web dist");
            app = app.fallback_service(ServeDir::new(web_dist));
        } else {
            tracing::warn!(path = %web_dist.display(), "SUITRUN_WEB_DIST set but path missing");
        }
    }

    let addr: SocketAddr = config
        .bind_addr
        .parse()
        .with_context(|| format!("invalid bind addr {}", config.bind_addr))?;
    tracing::info!(%addr, "suitrun listening");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

async fn run_worker(config: Config, interval_secs: u64) -> anyhow::Result<()> {
    let pool = connect_pool(&config).await?;
    tracing::info!(interval_secs, "worker started");

    loop {
        match jobs::reclaim_stale_jobs(&pool, jobs::STALE_LOCK).await {
            Ok(0) => {}
            Ok(n) => tracing::warn!(reclaimed = n, "reclaimed stale running jobs"),
            Err(e) => tracing::error!(error = %e, "failed to reclaim stale jobs"),
        }

        match jobs::claim_pending_jobs(&pool, 10).await {
            Ok(claimed) => {
                for job in claimed {
                    let started = std::time::Instant::now();
                    // Claim is already committed. Handlers are issue #6; do not
                    // mark an unhandled job done.
                    let outcome = jobs::outcome_for_kind(&job.kind);
                    match jobs::finish_claimed_job(&pool, job.id, &outcome).await {
                        Ok(true) => tracing::info!(
                            id = %job.id,
                            kind = %job.kind,
                            attempts = job.attempts,
                            outcome = outcome.status(),
                            error = outcome.error().unwrap_or(""),
                            elapsed_ms = started.elapsed().as_millis() as u64,
                            "job finished"
                        ),
                        Ok(false) => tracing::error!(
                            id = %job.id,
                            "job was no longer running when recording the outcome"
                        ),
                        Err(e) => {
                            tracing::error!(id = %job.id, error = %e, "failed to record job outcome")
                        }
                    }
                }
            }
            Err(e) => tracing::error!(error = %e, "failed to claim jobs"),
        }

        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
    }
}
