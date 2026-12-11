//! Shared request/response DTOs for Suitrun bulk ingest and artifacts.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Largest accepted result-artifact file (bytes). Multipart overhead sits on top.
pub const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;

/// Failure payload as reported by the runner, separate from the human `comment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RawFailure {
    /// Exception or assertion type, for example `AssertionError`.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub failure_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BulkResultItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_external_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_title: Option<String>,
    pub status: String,
    #[serde(default)]
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Optional fingerprint. Clustering fills this later when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_signature: Option<String>,
    /// Environment name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Retry number. `1` is the first execution. Negative values are rejected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_failure: Option<RawFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
    /// Project quarantine policy flag after this ingest (false on dry-run).
    #[serde(default)]
    pub quarantine_policy_enabled: bool,
    /// `tests.latest_status = failed` on the run after ingest (blocking when policy on).
    #[serde(default)]
    pub blocking_failures: i32,
}

/// Allowed artifact kinds on upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Screenshot,
    Trace,
    Video,
    Log,
    Other,
    /// Visual-triage baseline screenshot (`kind=baseline`).
    Baseline,
    /// Visual-triage candidate screenshot (`kind=actual`).
    Actual,
}

impl ArtifactKind {
    pub const ALL: &'static [Self] = &[
        Self::Screenshot,
        Self::Trace,
        Self::Video,
        Self::Log,
        Self::Other,
        Self::Baseline,
        Self::Actual,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Trace => "trace",
            Self::Video => "video",
            Self::Log => "log",
            Self::Other => "other",
            Self::Baseline => "baseline",
            Self::Actual => "actual",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ArtifactKindError> {
        let kind = raw.trim().to_ascii_lowercase();
        if kind.is_empty() {
            return Err(ArtifactKindError::Required);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|k| k.as_str() == kind)
            .ok_or(ArtifactKindError::Unknown)
    }

    fn kinds_csv() -> String {
        Self::ALL
            .iter()
            .map(|k| k.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactKindError {
    Required,
    Unknown,
}

impl std::fmt::Display for ArtifactKindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let list = ArtifactKind::kinds_csv();
        match self {
            Self::Required => write!(f, "kind is required ({list})"),
            Self::Unknown => write!(f, "kind must be one of: {list}"),
        }
    }
}

impl std::error::Error for ArtifactKindError {}

/// Minimal artifact list row used by the CLI duplicate check.
#[derive(Debug, Deserialize)]
pub struct ArtifactSha {
    pub kind: String,
    pub sha256: String,
}

/// Paginated list envelope (matches server `Page<T>` JSON).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunReportSummary {
    pub run_id: Uuid,
    pub total: i64,
    pub by_status: serde_json::Value,
}

/// One case diff row from `GET /runs/{id}/compare`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunCompareItem {
    /// `newly_failing` | `fixed` | `still_failing` | `only_in_head` | `only_in_base`
    pub bucket: String,
    pub case_id: Uuid,
    pub external_key: String,
    pub title: String,
    pub head_status: Option<String>,
    pub base_status: Option<String>,
    /// Quarantined status, active quarantine row, or flaky-candidate cluster on head **or** base.
    pub flaky_or_quarantined: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunCompare {
    pub head_run_id: Uuid,
    pub base_run_id: Uuid,
    pub items: Vec<RunCompareItem>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

/// Subset of a triage cluster used by CLI markdown summaries.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterBrief {
    pub signature: String,
    pub size: i32,
    pub effective_label: Option<String>,
    #[serde(default)]
    pub representative_text: String,
}
