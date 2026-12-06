//! Shared request/response DTOs for Suitrun bulk ingest and artifacts.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Largest accepted result-artifact file (bytes). Multipart overhead sits on top.
pub const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;

/// Failure payload as reported by the runner, separate from the human `comment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RawFailure {
    /// Exception or assertion type, for example `AssertionError`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub failure_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
}

impl RawFailure {
    pub fn is_empty(&self) -> bool {
        self.failure_type.is_none()
            && self.message.is_none()
            && self.stack.is_none()
            && self.stdout.is_none()
            && self.stderr.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BulkResultItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_external_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_title: Option<String>,
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_signature: Option<String>,
    /// Environment name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BulkResults {
    #[serde(default)]
    pub dry_run: bool,
    /// Fixed strategy: external_key_then_title
    #[serde(default = "default_match_strategy")]
    pub r#match: String,
    pub results: Vec<BulkResultItem>,
}

fn default_match_strategy() -> String {
    "external_key_then_title".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UnmatchedItem {
    pub index: i32,
    pub key: Option<String>,
    pub reason: String,
}

/// One result row inserted by bulk ingest. Empty when `dry_run` is true.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedResultRef {
    /// Index into the request `results` array.
    pub index: i32,
    pub result_id: Uuid,
    /// External key of the matched case.
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BulkIngestResponse {
    pub created: i32,
    pub matched: i32,
    pub unmatched: Vec<UnmatchedItem>,
    pub errors: Vec<serde_json::Value>,
    pub dry_run: bool,
    pub r#match: String,
    /// Ids created by this call, in request order. Empty on dry-run.
    /// Clients use `index` to attach artifacts that belonged to that input row.
    pub created_results: Vec<CreatedResultRef>,
}

/// Allowed artifact kinds on upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ArtifactKind {
    Screenshot,
    Trace,
    Video,
    Log,
    Other,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Trace => "trace",
            Self::Video => "video",
            Self::Log => "log",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ArtifactKindError> {
        let kind = raw.trim().to_ascii_lowercase();
        match kind.as_str() {
            "screenshot" => Ok(Self::Screenshot),
            "trace" => Ok(Self::Trace),
            "video" => Ok(Self::Video),
            "log" => Ok(Self::Log),
            "other" => Ok(Self::Other),
            "" => Err(ArtifactKindError::Required),
            _ => Err(ArtifactKindError::Unknown),
        }
    }
}

impl std::fmt::Display for ArtifactKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactKindError {
    Required,
    Unknown,
}

impl std::fmt::Display for ArtifactKindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Required => f.write_str(
                "kind is required (screenshot, trace, video, log, or other)",
            ),
            Self::Unknown => {
                f.write_str("kind must be one of: screenshot, trace, video, log, other")
            }
        }
    }
}

impl std::error::Error for ArtifactKindError {}

/// Minimal artifact list row used by the CLI duplicate check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ArtifactSha {
    pub kind: String,
    pub sha256: String,
}

/// Paginated list envelope (matches server `Page<T>` JSON).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}
