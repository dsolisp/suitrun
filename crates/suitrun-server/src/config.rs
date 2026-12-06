use std::path::PathBuf;

const DEFAULT_ADMIN_PASSWORD: &str = "adminadmin";
const DEFAULT_JWT_SECRET: &str = "dev-only-change-me-suitrun-secret";

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub jwt_secret: String,
    pub attachment_dir: PathBuf,
    pub web_dist: Option<PathBuf>,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_client_secret: Option<String>,
    pub public_url: String,
    pub bootstrap_admin_email: String,
    pub bootstrap_admin_password: String,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();
        Self {
            database_url: std::env::var("DATABASE_URL").unwrap_or_else(|_| {
                "postgres://suitrun:suitrun@127.0.0.1:5432/suitrun".into()
            }),
            bind_addr: std::env::var("SUITRUN_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            jwt_secret: std::env::var("SUITRUN_JWT_SECRET")
                .unwrap_or_else(|_| DEFAULT_JWT_SECRET.into()),
            attachment_dir: PathBuf::from(
                std::env::var("SUITRUN_ATTACHMENT_DIR")
                    .unwrap_or_else(|_| "./data/attachments".into()),
            ),
            web_dist: std::env::var("SUITRUN_WEB_DIST").ok().map(PathBuf::from),
            oidc_issuer: std::env::var("SUITRUN_OIDC_ISSUER").ok(),
            oidc_client_id: std::env::var("SUITRUN_OIDC_CLIENT_ID").ok(),
            oidc_client_secret: std::env::var("SUITRUN_OIDC_CLIENT_SECRET").ok(),
            public_url: std::env::var("SUITRUN_PUBLIC_URL")
                .unwrap_or_else(|_| "http://localhost:8080".into()),
            bootstrap_admin_email: std::env::var("SUITRUN_ADMIN_EMAIL")
                .unwrap_or_else(|_| "admin@suitrun.local".into()),
            bootstrap_admin_password: std::env::var("SUITRUN_ADMIN_PASSWORD")
                .unwrap_or_else(|_| DEFAULT_ADMIN_PASSWORD.into()),
        }
    }

    /// Call from `serve` only. Defaults are allowed when `SUITRUN_ENV` is `dev` or `test`.
    pub fn validate_for_serve(&self) -> anyhow::Result<()> {
        check_serve_secrets(
            &std::env::var("SUITRUN_ENV").unwrap_or_default(),
            &self.bootstrap_admin_password,
            &self.jwt_secret,
        )
        .map_err(anyhow::Error::msg)
    }
}

/// Pure startup gate used by `validate_for_serve` (and unit tests).
pub fn check_serve_secrets(env: &str, password: &str, secret: &str) -> Result<(), &'static str> {
    let env = env.trim().to_ascii_lowercase();
    if matches!(env.as_str(), "dev" | "development" | "test") {
        return Ok(());
    }
    if password.is_empty() || password == DEFAULT_ADMIN_PASSWORD || password.len() < 12 {
        return Err(
            "Refusing to start: set SUITRUN_ADMIN_PASSWORD to a non-default value of at least 12 characters, or set SUITRUN_ENV=dev|test",
        );
    }
    if secret.is_empty()
        || secret == DEFAULT_JWT_SECRET
        || secret == "change-me-in-production"
    {
        return Err(
            "Refusing to start: set SUITRUN_JWT_SECRET to a non-default value, or set SUITRUN_ENV=dev|test",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_serve_secrets_table() {
        let cases: &[(&str, &str, &str, bool)] = &[
            ("dev", "adminadmin", "dev-only-change-me-suitrun-secret", true),
            ("test", "adminadmin", "", true),
            ("development", "x", "y", true),
            ("", "correct-horse-battery", "not-a-default-secret", true),
            ("prod", "adminadmin", "not-a-default-secret", false),
            ("prod", "shortpass", "not-a-default-secret", false),
            ("prod", "correct-horse-battery", "dev-only-change-me-suitrun-secret", false),
            ("prod", "correct-horse-battery", "change-me-in-production", false),
            ("prod", "correct-horse-battery", "not-a-default-secret", true),
        ];
        for &(env, password, secret, ok) in cases {
            assert_eq!(
                check_serve_secrets(env, password, secret).is_ok(),
                ok,
                "env={env:?} password={password:?} secret={secret:?}"
            );
        }
    }
}
