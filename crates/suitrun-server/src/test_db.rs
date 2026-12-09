use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;

pub struct TestDb {
    pub pool: PgPool,
    pub attachment_dir: PathBuf,
    name: String,
    admin_url: String,
}

impl TestDb {
    pub async fn new() -> Self {
        Self::create(false).await
    }

    /// Pool emits `sqlx::query` tracing events for `with_sqlx_count` tests.
    pub async fn with_sql_log() -> Self {
        Self::create(true).await
    }

    async fn create(log_statements: bool) -> Self {
        let admin_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://suitrun:suitrun@127.0.0.1:5432/suitrun".into());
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
            .expect("connect to admin database; set DATABASE_URL to a superuser Postgres");

        sqlx::query(&format!("CREATE DATABASE \"{name}\""))
            .execute(&admin)
            .await
            .expect("create test database");
        admin.close().await;

        let url = url_with_database(&admin_url, &name);
        let mut opts = PgConnectOptions::from_str(&url).expect("parse test database url");
        // sqlx defaults to Info statement logs; only counting tests opt into Debug.
        opts = opts.log_statements(if log_statements {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Off
        });
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(opts)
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

macro_rules! db_test {
    ($name:ident, |$pool:ident, $dir:ident| $body:expr) => {
        db_test!($name, false, |$pool, $dir| $body);
    };
    ($name:ident, log_sql, |$pool:ident, $dir:ident| $body:expr) => {
        db_test!($name, true, |$pool, $dir| $body);
    };
    ($name:ident, $log_sql:expr, |$pool:ident, $dir:ident| $body:expr) => {
        #[tokio::test]
        #[allow(clippy::await_holding_lock)]
        async fn $name() {
            use futures::FutureExt;
            // Exclusive lock for statement-logging pools so captures stay isolated.
            let _sql_log_gate = if $log_sql {
                Some($crate::test_support::acquire_sql_log_pool_gate())
            } else {
                None
            };
            let db = if $log_sql {
                $crate::test_db::TestDb::with_sql_log().await
            } else {
                $crate::test_db::TestDb::new().await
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
