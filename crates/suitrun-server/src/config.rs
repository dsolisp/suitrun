use std::path::PathBuf;
use std::time::Duration;

const DEFAULT_ADMIN_PASSWORD: &str = "adminadmin";

/// OpenAI-compatible AI settings (labeling, draft, embeddings). Off by default.
#[derive(Clone, Debug)]
pub struct AiConfig {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    /// Embedding model id. Must produce [`crate::embeddings::EMBEDDING_DIM`]-d vectors.
    pub embedding_model: String,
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
            embedding_model: "nomic-embed-text".into(),
            api_key: None,
            timeout: Duration::from_secs(60),
            shadow: false,
        }
    }
}

impl AiConfig {
    pub(crate) fn from_env() -> Self {
        let defaults = Self::default();
        Self {
            enabled: env_flag("SUITRUN_AI_ENABLED"),
            base_url: env_nonempty("SUITRUN_AI_BASE_URL")
                .map(|u| u.trim_end_matches('/').to_string())
                .unwrap_or(defaults.base_url),
            model: env_nonempty("SUITRUN_AI_MODEL").unwrap_or(defaults.model),
            embedding_model: env_nonempty("SUITRUN_AI_EMBEDDING_MODEL")
                .unwrap_or(defaults.embedding_model),
            api_key: env_nonempty("SUITRUN_AI_API_KEY"),
            timeout: env_nonempty("SUITRUN_AI_TIMEOUT_SECS")
                .and_then(|raw| raw.parse::<u64>().ok())
                .map(|secs| Duration::from_secs(secs.max(1)))
                .unwrap_or(defaults.timeout),
            shadow: env_flag("SUITRUN_TRIAGE_SHADOW"),
        }
    }
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_flag(name: &str) -> bool {
    matches!(
        env_nonempty(name).as_deref(),
        Some("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON")
    )
}

fn parse_domain_list(raw: Option<String>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(|d| d.trim().trim_start_matches('@').to_ascii_lowercase())
            .filter(|d| !d.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

pub(crate) fn oidc_email_domain_allowed(email: &str, allowed: &[String]) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let Some((_, domain)) = email.rsplit_once('@') else {
        return false;
    };
    let domain = domain.trim().to_ascii_lowercase();
    !domain.is_empty() && allowed.iter().any(|d| d == &domain)
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub attachment_dir: PathBuf,
    pub web_dist: Option<PathBuf>,
    /// Public base URL of this Suitrun instance (no trailing slash), e.g. https://suitrun.example.
    /// Required for OIDC; callback is `{public_url}/api/v1/auth/oidc/callback`.
    pub public_url: Option<String>,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    /// Optional. Omit for public clients (PKCE-only).
    pub oidc_client_secret: Option<String>,
    /// When non-empty, first-time OIDC users must have a verified email in one of these domains.
    pub oidc_allowed_domains: Vec<String>,
    pub bootstrap_admin_email: String,
    pub bootstrap_admin_password: String,
    /// GitHub personal access / app token for one-click issues. Never returned by the API.
    pub github_token: Option<String>,
    /// GitHub REST API base (no trailing slash). Override in tests for a mock server.
    pub github_api_base: String,
    pub ai: AiConfig,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();
        Self {
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://suitrun:suitrun@127.0.0.1:5432/suitrun".into()),
            bind_addr: std::env::var("SUITRUN_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            attachment_dir: PathBuf::from(
                std::env::var("SUITRUN_ATTACHMENT_DIR")
                    .unwrap_or_else(|_| "./data/attachments".into()),
            ),
            web_dist: std::env::var("SUITRUN_WEB_DIST").ok().map(PathBuf::from),
            public_url: env_nonempty("SUITRUN_PUBLIC_URL").map(|u| u.trim_end_matches('/').into()),
            oidc_issuer: env_nonempty("SUITRUN_OIDC_ISSUER")
                .map(|u| u.trim_end_matches('/').into()),
            oidc_client_id: env_nonempty("SUITRUN_OIDC_CLIENT_ID"),
            oidc_client_secret: env_nonempty("SUITRUN_OIDC_CLIENT_SECRET"),
            oidc_allowed_domains: parse_domain_list(env_nonempty("SUITRUN_OIDC_ALLOWED_DOMAINS")),
            bootstrap_admin_email: std::env::var("SUITRUN_ADMIN_EMAIL")
                .unwrap_or_else(|_| "admin@suitrun.local".into()),
            bootstrap_admin_password: std::env::var("SUITRUN_ADMIN_PASSWORD")
                .unwrap_or_else(|_| DEFAULT_ADMIN_PASSWORD.into()),
            github_token: env_nonempty("SUITRUN_GITHUB_TOKEN"),
            github_api_base: env_nonempty("SUITRUN_GITHUB_API_BASE")
                .map(|u| u.trim_end_matches('/').into())
                .unwrap_or_else(|| "https://api.github.com".into()),
            ai: AiConfig::from_env(),
        }
    }

    pub fn oidc_enabled(&self) -> bool {
        self.oidc_issuer.is_some() && self.oidc_client_id.is_some() && self.public_url.is_some()
    }

    /// True when a GitHub token is configured (repo is still per-project).
    pub fn github_issues_enabled(&self) -> bool {
        self.github_token.is_some()
    }

    /// True when allowlist is empty or `email`'s domain matches (case-insensitive).
    pub fn oidc_email_allowed(&self, email: &str) -> bool {
        oidc_email_domain_allowed(email, &self.oidc_allowed_domains)
    }

    /// Call from `serve` only. Defaults are allowed when `SUITRUN_ENV` is `dev` or `test`.
    pub fn validate_for_serve(&self) -> anyhow::Result<()> {
        check_serve_secrets(
            &std::env::var("SUITRUN_ENV").unwrap_or_default(),
            &self.bootstrap_admin_password,
        )
        .map_err(anyhow::Error::msg)
    }
}

/// Pure startup gate used by `validate_for_serve` (and unit tests).
pub fn check_serve_secrets(env: &str, password: &str) -> Result<(), &'static str> {
    let env = env.trim().to_ascii_lowercase();
    if matches!(env.as_str(), "dev" | "development" | "test") {
        return Ok(());
    }
    if password.is_empty() || password == DEFAULT_ADMIN_PASSWORD || password.len() < 12 {
        return Err(
            "Refusing to start: set SUITRUN_ADMIN_PASSWORD to a non-default value of at least 12 characters, or set SUITRUN_ENV=dev|test",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oidc_domain_allowlist() {
        assert!(oidc_email_domain_allowed("a@x.com", &[]));
        let allowed = ["example.com".to_string()];
        assert!(oidc_email_domain_allowed("a@ExAmPle.com", &allowed));
        assert!(!oidc_email_domain_allowed("a@other.com", &allowed));
        assert!(!oidc_email_domain_allowed("nodomain", &allowed));
        let acme = ["acme.io".to_string()];
        assert!(oidc_email_domain_allowed("dev@acme.io", &acme));
        assert!(!oidc_email_domain_allowed("x@evil-acme.io", &acme));
        assert!(!oidc_email_domain_allowed("x@acme.io.evil.com", &acme));
        assert!(!oidc_email_domain_allowed("x@sub.acme.io", &acme));
        assert!(!oidc_email_domain_allowed("x@acme.io.", &acme));
        assert_eq!(
            parse_domain_list(Some(" @Acme.IO, beta.com ,".into())),
            vec!["acme.io".to_string(), "beta.com".to_string()]
        );
    }

    #[test]
    fn check_serve_secrets_table() {
        let cases: &[(&str, &str, bool)] = &[
            ("dev", "adminadmin", true),
            ("test", "adminadmin", true),
            ("development", "x", true),
            ("", "correct-horse-battery", true),
            ("prod", "adminadmin", false),
            ("prod", "shortpass", false),
            ("prod", "correct-horse-battery", true),
        ];
        for &(env, password, ok) in cases {
            assert_eq!(
                check_serve_secrets(env, password).is_ok(),
                ok,
                "env={env:?} password={password:?}"
            );
        }
    }
}
