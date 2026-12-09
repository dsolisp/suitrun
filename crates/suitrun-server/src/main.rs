use std::net::SocketAddr;
use std::time::{Duration, Instant};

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
            config.validate_for_serve()?;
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
        .nest("/api/v1", api::serve_router(state.clone()))
        .merge(openapi::swagger_router())
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(TraceLayer::new_for_http());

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
    // Connect info feeds tower_governor's IP key on /auth/login.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

async fn run_worker(config: Config, interval_secs: u64) -> anyhow::Result<()> {
    let pool = connect_pool(&config).await?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("migration failed")?;
    let state = AppState::new(pool, config);
    tracing::info!(
        interval_secs,
        max_attempts = jobs::MAX_ATTEMPTS,
        stale_lock_secs = jobs::STALE_LOCK.as_secs(),
        "worker started"
    );

    // At most hourly; no config knob (issue #84).
    let mut last_purge = Instant::now()
        .checked_sub(Duration::from_secs(3600))
        .unwrap_or_else(Instant::now);
    loop {
        if last_purge.elapsed() >= Duration::from_secs(3600) {
            match suitrun::purge::run_purge(&state.db, &state.config.attachment_dir).await {
                Ok(stats) => {
                    tracing::info!(
                        sessions = stats.sessions,
                        idempotency_keys = stats.idempotency_keys,
                        jobs = stats.jobs,
                        webhook_deliveries = stats.webhook_deliveries,
                        orphan_files = stats.orphan_files,
                        "purge finished"
                    );
                    last_purge = Instant::now();
                }
                Err(error) => tracing::error!(error = ?error, "purge failed"),
            }
        }
        let clients = jobs::WorkerClients::from_state(&state);
        if let Err(error) = jobs::run_once(&state.db, &clients, 10).await {
            tracing::error!(error = %error, "worker iteration failed");
        }
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
    }
}
