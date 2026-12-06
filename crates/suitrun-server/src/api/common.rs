use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct ListQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

pub(crate) fn default_limit() -> i64 {
    50
}

pub(crate) fn clamp_limit(limit: i64) -> i64 {
    limit.clamp(1, 200)
}
