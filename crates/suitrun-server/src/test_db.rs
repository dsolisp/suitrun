use std::path::PathBuf;
use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

pub struct TestDb {
    pub pool: PgPool,
    pub attachment_dir: PathBuf,
    name: String,
    admin_url: String,
}

impl TestDb {
    /// Connect using `DATABASE_URL`, create an isolated database, apply migrations.
    /// Returns `None` when `DATABASE_URL` is unset so unit tests still run offline.
    pub async fn try_new() -> Option<Self> {
        let admin_url = match std::env::var("DATABASE_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => return None,
        };
        Some(Self::connect(admin_url).await)
    }

    async fn connect(admin_url: String) -> Self {
        let name = format!("suitrun_it_{}", Uuid::new_v4().simple());
        assert!(
            name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "test database name must be a safe identifier"
        );

        let admin = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&admin_url)
            .await
            .expect("connect to admin database; set DATABASE_URL to a Postgres role that can CREATE DATABASE");

        sqlx::query(&format!("CREATE DATABASE \"{name}\""))
            .execute(&admin)
            .await
            .expect("create test database");
        admin.close().await;

        let url = url_with_database(&admin_url, &name);
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&url)
            .await
            .expect("connect to test database");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("apply migrations");

        let attachment_dir = std::env::temp_dir().join(&name);
        std::fs::create_dir_all(&attachment_dir).expect("attachment dir");

        Self {
            pool,
            attachment_dir,
            name,
            admin_url,
        }
    }

    pub async fn cleanup(self) {
        self.pool.close().await;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&self.admin_url)
            .await
            .expect("reconnect admin database");
        let _ = sqlx::query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()",
        )
        .bind(&self.name)
        .execute(&admin)
        .await;
        sqlx::query(&format!("DROP DATABASE IF EXISTS \"{}\"", self.name))
            .execute(&admin)
            .await
            .expect("drop test database");
        admin.close().await;
        let _ = std::fs::remove_dir_all(&self.attachment_dir);
    }
}

fn url_with_database(url: &str, database: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, format!("?{query}")),
        None => (url, String::new()),
    };
    let slash = base.rfind('/').expect("database url path");
    format!("{}{}{}", &base[..=slash], database, query)
}

/// Runs a Postgres-backed test when `DATABASE_URL` is set; otherwise skips.
///
/// CI sets `DATABASE_URL` on the `rust` job. Locally:
/// `DATABASE_URL=postgres://suitrun:suitrun@127.0.0.1:5432/suitrun cargo test -p suitrun`
macro_rules! db_test {
    ($name:ident, |$pool:ident, $dir:ident| $body:expr) => {
        #[tokio::test]
        async fn $name() {
            use futures::FutureExt;
            let Some(db) = $crate::test_db::TestDb::try_new().await else {
                eprintln!(
                    "skipping {}: set DATABASE_URL to run Postgres integration tests",
                    stringify!($name)
                );
                return;
            };
            let $pool = db.pool.clone();
            let $dir = db.attachment_dir.clone();
            let result = std::panic::AssertUnwindSafe(async move { $body })
                .catch_unwind()
                .await;
            db.cleanup().await;
            if let Err(panic) = result {
                std::panic::resume_unwind(panic);
            }
        }
    };
}
