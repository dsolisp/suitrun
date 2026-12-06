use std::path::PathBuf;
use std::time::Duration;

const DEFAULT_ADMIN_PASSWORD: &str = "adminadmin";
const DEFAULT_JWT_SECRET: &str = "dev-only-change-me-suitrun-secret";

/// OpenAI-compatible labeling settings (issue #8). Off by default.
#[derive(Clone, Debug)]
pub struct AiConfig {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
    pub shadow: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "gpt-oss:20b".into(),
            api_key: None,
            timeout: Duration::from_secs(60),
            shadow: false,
        }
    }
}

impl AiConfig {
    fn from_env() -> Self {
        let mut base_url = Self::default().base_url;
        if let Ok(url) = std::env::var("SUITRUN_AI_BASE_URL") {
            let url = url.trim();
            if !url.is_empty() {
                base_url = url.trim_end_matches('/').to_string();
            }
        }
        let mut model = Self::default().model;
        if let Ok(m) = std::env::var("SUITRUN_AI_MODEL") {
            let m = m.trim();
            if !m.is_empty() {
                model = m.to_string();
            }
        }
        let timeout = std::env::var("SUITRUN_AI_TIMEOUT_SECS")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .map(|secs| Duration::from_secs(secs.max(1)))
            .unwrap_or_else(|| Self::default().timeout);
        Self {
            enabled: env_flag("SUITRUN_AI_ENABLED"),
            base_url,
            model,
            api_key: std::env::var("SUITRUN_AI_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            timeout,
            shadow: env_flag("SUITRUN_TRIAGE_SHADOW"),
        }
    }
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).ok().as_deref().map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON")
    )
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub jwt_secret: String,
    pub attachment_dir: PathBuf,
    pub web_dist: Option<PathBuf>,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub bootstrap_admin_email: String,
    pub bootstrap_admin_password: String,
    pub ai: AiConfig,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();
        Self {
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://suitrun:suitrun@127.0.0.1:5432/suitrun".into()),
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
            bootstrap_admin_email: std::env::var("SUITRUN_ADMIN_EMAIL")
                .unwrap_or_else(|_| "admin@suitrun.local".into()),
            bootstrap_admin_password: std::env::var("SUITRUN_ADMIN_PASSWORD")
                .unwrap_or_else(|_| DEFAULT_ADMIN_PASSWORD.into()),
            ai: AiConfig::from_env(),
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
    if secret.is_empty() || secret == DEFAULT_JWT_SECRET || secret == "change-me-in-production" {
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
            (
                "dev",
                "adminadmin",
                "dev-only-change-me-suitrun-secret",
                true,
            ),
            ("test", "adminadmin", "", true),
            ("development", "x", "y", true),
            ("", "correct-horse-battery", "not-a-default-secret", true),
            ("prod", "adminadmin", "not-a-default-secret", false),
            ("prod", "shortpass", "not-a-default-secret", false),
            (
                "prod",
                "correct-horse-battery",
                "dev-only-change-me-suitrun-secret",
                false,
            ),
            (
                "prod",
                "correct-horse-battery",
                "change-me-in-production",
                false,
            ),
            (
                "prod",
                "correct-horse-battery",
                "not-a-default-secret",
                true,
            ),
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
