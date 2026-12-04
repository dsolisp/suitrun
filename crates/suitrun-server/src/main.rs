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
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use suitrun::{
    api, auth, config::Config, openapi, state::AppState,
};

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
        let jobs: Vec<(uuid::Uuid, String, serde_json::Value, i32)> = sqlx::query_as(
            r#"
            SELECT id, kind, payload, attempts
            FROM job_queue
            WHERE status = 'pending' AND run_at <= now()
            ORDER BY run_at
            LIMIT 10
            FOR UPDATE SKIP LOCKED
            "#,
        )
        .fetch_all(&pool)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %e, "failed to poll job_queue");
            Vec::new()
        });

        for (id, kind, payload, attempts) in jobs {
            tracing::info!(%id, %kind, attempts, ?payload, "processing job");
            let result = sqlx::query(
                r#"
                UPDATE job_queue
                SET status = 'done', locked_at = now(), attempts = attempts + 1
                WHERE id = $1
                "#,
            )
            .bind(id)
            .execute(&pool)
            .await;

            if let Err(e) = result {
                tracing::error!(%id, error = %e, "failed to mark job done");
                let _ = sqlx::query(
                    r#"
                    UPDATE job_queue
                    SET status = 'pending', attempts = attempts + 1, last_error = $2, locked_at = now()
                    WHERE id = $1
                    "#,
                )
                .bind(id)
                .bind(e.to_string())
                .execute(&pool)
                .await;
            }
        }

        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
    }
}
