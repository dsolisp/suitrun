use std::path::PathBuf;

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
                .unwrap_or_else(|_| "dev-only-change-me-suitrun-secret".into()),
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
                .unwrap_or_else(|_| "adminadmin".into()),
        }
    }
}
