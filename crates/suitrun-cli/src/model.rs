//! Parsed CI results, before they are posted.

use std::path::PathBuf;

use serde_json::{json, Value};

/// Text kept out of the human `comment`. JSON keys match the API `raw_failure` object.
pub const RAW_TEXT_LIMIT: usize = 64 * 1024;

/// Largest file the artifact API accepts.
pub const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiContext {
    pub env: Option<String>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub attempt: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawFailure {
    pub failure_type: Option<String>,
    pub message: Option<String>,
    pub stack: Option<String>,
    pub stdout: Option<String>,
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

    pub fn cap(&mut self) {
        self.failure_type = self.failure_type.take().map(|s| cap_text(s, 200));
        self.message = self.message.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
        self.stack = self.stack.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
        self.stdout = self.stdout.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
        self.stderr = self.stderr.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
    }

    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        if let Some(value) = &self.failure_type {
            obj.insert("type".into(), json!(value));
        }
        if let Some(value) = &self.message {
            obj.insert("message".into(), json!(value));
        }
        if let Some(value) = &self.stack {
            obj.insert("stack".into(), json!(value));
        }
        if let Some(value) = &self.stdout {
            obj.insert("stdout".into(), json!(value));
        }
        if let Some(value) = &self.stderr {
            obj.insert("stderr".into(), json!(value));
        }
        Value::Object(obj)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactBody {
    Path(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedArtifact {
    pub kind: String,
    pub filename: String,
    pub content_type: String,
    pub body: ArtifactBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCase {
    pub external_key: String,
    pub title: String,
    pub status: String,
    pub comment: String,
    pub elapsed_ms: Option<i32>,
    /// Per-test attempt. Overrides [`CiContext::attempt`] when set.
    pub attempt: Option<i32>,
    pub raw_failure: Option<RawFailure>,
    pub artifacts: Vec<PlannedArtifact>,
}

impl ParsedCase {
    /// Bulk item. `elapsed_ms` is always present (null when unknown) so the payload
    /// stays compatible with the historical CLI body.
    pub fn to_bulk_item(&self, ctx: &CiContext) -> Value {
        let mut item = json!({
            "case_external_key": self.external_key,
            "case_title": self.title,
            "status": self.status,
            "comment": self.comment,
            "elapsed_ms": self.elapsed_ms,
        });
        if let Some(env) = &ctx.env {
            item["env"] = json!(env);
        }
        if let Some(commit_sha) = &ctx.commit_sha {
            item["commit_sha"] = json!(commit_sha);
        }
        if let Some(branch) = &ctx.branch {
            item["branch"] = json!(branch);
        }
        if let Some(attempt) = self.attempt.or(ctx.attempt) {
            item["attempt"] = json!(attempt);
        }
        if let Some(raw) = &self.raw_failure {
            if !raw.is_empty() {
                item["raw_failure"] = raw.to_json();
            }
        }
        item
    }
}

pub fn blank_to_none(value: impl AsRef<str>) -> Option<String> {
    let trimmed = value.as_ref().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn cap_text(value: String, limit: usize) -> String {
    if value.len() <= limit {
        return value;
    }
    let mut end = limit;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = value[..end].to_string();
    out.push_str("\n…[truncated]");
    out
}

pub fn first_line(value: &str) -> &str {
    value.lines().next().unwrap_or("").trim()
}

pub fn truncate_chars(value: &str, max_chars: usize) -> String {
    let count = value.chars().count();
    if count <= max_chars {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Short comment. The stack and logs stay in `raw_failure`.
pub fn readable_comment(
    failure_type: Option<&str>,
    message: Option<&str>,
    stack: Option<&str>,
) -> String {
    let message = message.map(first_line).filter(|s| !s.is_empty());
    let failure_type = failure_type.map(str::trim).filter(|s| !s.is_empty());
    let text = match (failure_type, message) {
        (Some(ty), Some(message)) => {
            let prefix = format!("{ty}:");
            if message.starts_with(&prefix) || message == ty {
                message.to_string()
            } else {
                format!("{ty}: {message}")
            }
        }
        (None, Some(message)) => message.to_string(),
        (Some(ty), None) => ty.to_string(),
        (None, None) => first_line(stack.unwrap_or("")).to_string(),
    };
    truncate_chars(text.trim(), 500)
}

pub fn join_parts(parts: &[String]) -> Option<String> {
    let parts: Vec<&str> = parts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n---\n"))
    }
}

pub fn infer_error_type(message: &str) -> Option<String> {
    let head = first_line(message).split(':').next()?.trim();
    if head.is_empty() || head.len() > 100 {
        return None;
    }
    let ident = head
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    let named = head.ends_with("Error") || head.ends_with("Exception") || head == "Error";
    if ident && named {
        Some(head.to_string())
    } else {
        None
    }
}

pub fn decode_b64(raw: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()
}
