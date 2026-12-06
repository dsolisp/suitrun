//! Secret redaction for `raw_failure` before persistence.
//!
//! Logs and stacks often contain tokens. These patterns replace the secret
//! material with a fixed placeholder. The goal is storage hygiene, not a
//! guarantee that every secret shape is caught.

use regex::Regex;
use std::sync::OnceLock;

use crate::api::RawFailure;

const PLACEHOLDER: &str = "[REDACTED]";

struct Rule {
    re: Regex,
    replacement: String,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let compile = |pattern: &str, replacement: String| Rule {
            re: Regex::new(pattern).expect("redaction regex"),
            replacement,
        };
        vec![
            compile(
                r"(?i)(authorization\s*[:=]\s*bearer\s+)\S+",
                format!("${{1}}{PLACEHOLDER}"),
            ),
            compile(
                r"(?i)(authorization\s*[:=]\s*basic\s+)\S+",
                format!("${{1}}{PLACEHOLDER}"),
            ),
            compile(
                r"(?i)\bbearer\s+[A-Za-z0-9\-._~+/]+=*",
                PLACEHOLDER.to_string(),
            ),
            compile(r"(?i)\bbasic\s+[A-Za-z0-9+/]+=*", PLACEHOLDER.to_string()),
            compile(
                r#"(?i)(\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|id[_-]?token|refresh[_-]?token|client[_-]?secret|secret[_-]?key|private[_-]?key)\s*[:=]\s*["']?)[^\s"'&,;]+"#,
                format!("${{1}}{PLACEHOLDER}"),
            ),
            compile(
                r"(?i)(\bx-api-key\s*[:=]\s*)\S+",
                format!("${{1}}{PLACEHOLDER}"),
            ),
            compile(
                r"(?i)\b((?:SECRET|PASSWORD|PASSWD|TOKEN|API_KEY|ACCESS_KEY|PRIVATE_KEY|CLIENT_SECRET)[A-Z0-9_]*)\s*=\s*\S+",
                format!("${{1}}={PLACEHOLDER}"),
            ),
            compile(
                r"(?i)(://[^/\s:@]+:)[^/\s@]+(@)",
                format!("${{1}}{PLACEHOLDER}${{2}}"),
            ),
            compile(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", PLACEHOLDER.to_string()),
            compile(r"\bsk_live_[A-Za-z0-9]{16,}\b", PLACEHOLDER.to_string()),
            compile(r"\bsk_test_[A-Za-z0-9]{16,}\b", PLACEHOLDER.to_string()),
            compile(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", PLACEHOLDER.to_string()),
            compile(r"\bAKIA[0-9A-Z]{16}\b", PLACEHOLDER.to_string()),
        ]
    })
}

/// Replace known secret shapes in `text` with `[REDACTED]`.
pub fn redact_text(text: &str) -> String {
    let mut out = text.to_string();
    for rule in rules() {
        out = rule
            .re
            .replace_all(&out, rule.replacement.as_str())
            .into_owned();
    }
    out
}

fn redact_opt(value: &Option<String>) -> Option<String> {
    value.as_ref().map(|text| redact_text(text))
}

/// Redact every text field on a raw failure payload.
pub fn redact_raw_failure(raw: &RawFailure) -> RawFailure {
    RawFailure {
        failure_type: redact_opt(&raw.failure_type),
        message: redact_opt(&raw.message),
        stack: redact_opt(&raw.stack),
        stdout: redact_opt(&raw.stdout),
        stderr: redact_opt(&raw.stderr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_bearer_basic_and_url_password() {
        let text = concat!(
            "Authorization: Bearer abc.def.ghi\n",
            "authorization: Basic dXNlcjpwYXNz\n",
            "curl https://user:s3cret@example.com/api\n",
        );
        let out = redact_text(text);
        assert!(!out.contains("abc.def.ghi"), "{out}");
        assert!(!out.contains("dXNlcjpwYXNz"), "{out}");
        assert!(!out.contains("s3cret"), "{out}");
        assert!(out.contains("://user:[REDACTED]@example.com"), "{out}");
        assert!(out.contains("[REDACTED]"));
    }

    #[test]
    fn redacts_env_style_and_api_key_patterns() {
        let text = "API_KEY=sk-live-abc123 TOKEN=zzz SECRET_TOKEN=shh\n\
                    api_key: \"visible-secret\"\n\
                    x-api-key: header-secret\n\
                    ghp_abcdefghijklmnopqrstuvwx\n\
                    AKIAIOSFODNN7EXAMPLE";
        let out = redact_text(text);
        assert!(!out.contains("sk-live-abc123"), "{out}");
        assert!(!out.contains("=zzz"), "{out}");
        assert!(!out.contains("shh"), "{out}");
        assert!(!out.contains("visible-secret"), "{out}");
        assert!(!out.contains("header-secret"), "{out}");
        assert!(!out.contains("ghp_abcdefghijklmnopqrstuvwx"), "{out}");
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"), "{out}");
        assert!(out.contains("[REDACTED]"));
    }

    #[test]
    fn leaves_ordinary_failure_text_alone() {
        let text = "AssertionError: expected true but was false\nat Foo.java:12";
        assert_eq!(redact_text(text), text);
    }

    #[test]
    fn redacts_raw_failure_fields() {
        let raw = RawFailure {
            failure_type: Some("Error".into()),
            message: Some("token=supersecret".into()),
            stack: Some("Authorization: Bearer xyz".into()),
            stdout: Some("ok".into()),
            stderr: Some("PASSWORD=hunter2".into()),
        };
        let out = redact_raw_failure(&raw);
        assert_eq!(out.failure_type.as_deref(), Some("Error"));
        assert!(!out.message.as_deref().unwrap().contains("supersecret"));
        assert!(!out.stack.as_deref().unwrap().contains("xyz"));
        assert_eq!(out.stdout.as_deref(), Some("ok"));
        assert!(!out.stderr.as_deref().unwrap().contains("hunter2"));
    }
}
