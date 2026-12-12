//! Parsed CI results, before they are posted.

use std::path::PathBuf;

use suitrun_api_types::BulkResultItem;

pub use suitrun_api_types::RawFailure;

/// Text kept out of the human `comment`.
pub const RAW_TEXT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiContext {
    pub env: Option<String>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub attempt: Option<i32>,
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
    pub fn to_bulk_item(&self, ctx: &CiContext) -> BulkResultItem {
        let raw_failure = self.raw_failure.clone().filter(|raw| !raw.is_empty());
        BulkResultItem {
            test_id: None,
            case_external_key: Some(self.external_key.clone()),
            case_title: Some(self.title.clone()),
            status: self.status.clone(),
            comment: self.comment.clone(),
            elapsed_ms: self.elapsed_ms,
            error_signature: None,
            env: ctx.env.clone(),
            commit_sha: ctx.commit_sha.clone(),
            branch: ctx.branch.clone(),
            attempt: self.attempt.or(ctx.attempt),
            raw_failure,
        }
    }
}

/// Cap raw failure text fields before they leave the CLI.
/// ANSI is stripped once at ingest; do not strip again here.
pub fn cap_raw_failure(raw: &mut RawFailure) {
    raw.failure_type = raw.failure_type.take().map(|s| cap_text(s, 200));
    raw.message = raw.message.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
    raw.stack = raw.stack.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
    raw.stdout = raw.stdout.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
    raw.stderr = raw.stderr.take().map(|s| cap_text(s, RAW_TEXT_LIMIT));
}

pub fn blank_to_none(value: impl AsRef<str>) -> Option<String> {
    let trimmed = value.as_ref().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Strip well-formed CSI (`ESC [ [0-?]* [ -/]* [@-~]`) and OSC
/// (`ESC ] … BEL` / `ESC ] … ESC \`) sequences. Malformed or unterminated
/// sequences are left as raw characters so later text is not eaten.
pub fn strip_ansi(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    // CSI: ESC [ [0-?]* [ -/]* [@-~]
                    if let Some(end) = match_csi(bytes, i + 2) {
                        i = end;
                        continue;
                    }
                }
                b']' => {
                    // OSC: ESC ] … BEL or ESC \
                    if let Some(end) = match_osc(bytes, i + 2) {
                        i = end;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = value[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Return index after a well-formed CSI starting at `start` (byte after `ESC [`).
fn match_csi(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() && (0x30..=0x3f).contains(&bytes[i]) {
        i += 1;
    }
    while i < bytes.len() && (0x20..=0x2f).contains(&bytes[i]) {
        i += 1;
    }
    if i < bytes.len() && (0x40..=0x7e).contains(&bytes[i]) {
        Some(i + 1)
    } else {
        None
    }
}

/// Return index after a well-formed OSC starting at `start` (byte after `ESC ]`).
fn match_osc(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == 0x07 {
            return Some(i + 1);
        }
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                return Some(i + 2);
            }
            // ESC not starting ST — malformed / nested; do not consume.
            return None;
        }
        i += 1;
    }
    None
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
/// Inputs should already be ANSI-stripped once at ingest.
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
    let named = head.ends_with("Error") || head.ends_with("Exception");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_single_pass_leaves_csi_inside_malformed_osc() {
        // CSI nested in an OSC that aborts on inner ESC — single strip only removes CSI.
        let input = "\u{1b}]8;;u\u{1b}[31m\u{7}Error: z";
        let once = strip_ansi(input);
        assert_eq!(once, "\u{1b}]8;;u\u{7}Error: z");
        assert_ne!(once, "Error: z");
        // A second pass would eat the leftover OSC — callers must strip exactly once.
        assert_eq!(strip_ansi(&once), "Error: z");
    }
}
