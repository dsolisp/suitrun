//! Stack / message normalization and error fingerprints (issue #7).
//!
//! # Normalization rules
//!
//! The canonical string is `type`, then `message`, then up to
//! [`TOP_FRAMES`] stack frames, each on its own line. Before hashing we:
//!
//! 1. Replace ISO-8601 and common date/time stamps with `<TIMESTAMP>`.
//! 2. Replace UUID v1–v5 hex forms with `<UUID>`.
//! 3. Replace `0x`-prefixed hex addresses with `<ADDR>`.
//! 4. Strip trailing `:line` and `:line:column` from stack frames (and
//!    Playwright-style `(line:column)` suffixes) so churning numbers do not
//!    split clusters.
//! 5. Replace absolute Unix/Windows paths with `<PATH>/basename`.
//! 6. Replace temp-dir prefixes (`/tmp/…`, `%TEMP%`, `TemporaryDirectory`) with
//!    `<TMP>`.
//! 7. Replace long (≥8 digit) pure numeric ids with `<NUM>`.
//! 8. Collapse runs of whitespace to a single space and trim.
//!
//! `error_signature` is the first [`SIGNATURE_HEX_LEN`] lowercase hex characters
//! of SHA-256 over the UTF-8 canonical string. Two failures that differ only in
//! the volatile tokens above share a signature.

use sha2::{Digest, Sha256};

use crate::api::RawFailure;

/// How many stack frames feed the fingerprint.
pub const TOP_FRAMES: usize = 8;

/// Stored signature length (16–32 hex chars per the triage spec).
pub const SIGNATURE_HEX_LEN: usize = 32;

/// Build the fingerprint for a raw failure, or `None` when there is nothing to hash.
pub fn signature_from_raw(raw: &RawFailure) -> Option<String> {
    let canonical = canonical_from_parts(
        raw.failure_type.as_deref(),
        raw.message.as_deref(),
        raw.stack.as_deref(),
    )?;
    Some(hash_canonical(&canonical))
}

/// SHA-256 hex prefix of an already-normalized canonical string.
pub fn hash_canonical(canonical: &str) -> String {
    let digest = Sha256::digest(canonical.as_bytes());
    let hex = hex::encode(digest);
    hex[..SIGNATURE_HEX_LEN].to_string()
}

/// Normalize type + message + top stack frames into one canonical string.
pub fn canonical_from_parts(
    failure_type: Option<&str>,
    message: Option<&str>,
    stack: Option<&str>,
) -> Option<String> {
    let ty = normalize_text(failure_type.unwrap_or(""));
    let msg = normalize_text(message.unwrap_or(""));
    let frames: Vec<String> = stack_frames(stack.unwrap_or(""))
        .into_iter()
        .take(TOP_FRAMES)
        .map(|frame| normalize_frame(&frame))
        .filter(|frame| !frame.is_empty())
        .collect();

    if ty.is_empty() && msg.is_empty() && frames.is_empty() {
        return None;
    }

    let mut parts = Vec::with_capacity(2 + frames.len());
    if !ty.is_empty() {
        parts.push(ty);
    }
    if !msg.is_empty() {
        parts.push(msg);
    }
    parts.extend(frames);
    Some(parts.join("\n"))
}

/// Split a stack blob into frame lines (Java/Python/JS-ish).
pub fn stack_frames(stack: &str) -> Vec<String> {
    stack
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            line.starts_with("at ")
                || line.starts_with('\t')
                || line.contains("://")
                || line.contains(".java:")
                || line.contains(".py\"")
                || line.contains(".ts:")
                || line.contains(".js:")
                || line.contains("File \"")
                || line.starts_with("Caused by:")
                || (!line.contains(' ') && line.contains(':'))
                || line.chars().next().is_some_and(|c| c == ' ')
        })
        .map(|line| line.trim().to_string())
        .collect()
}

/// Prefer a short original stack for the cluster representative display text.
pub fn representative_text(raw: &RawFailure) -> String {
    let mut parts = Vec::new();
    if let Some(ty) = raw.failure_type.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(ty.to_string());
    }
    if let Some(message) = raw.message.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(message.lines().next().unwrap_or(message).to_string());
    }
    if let Some(stack) = raw.stack.as_deref() {
        let frames = stack_frames(stack);
        let take = frames.iter().take(3).cloned().collect::<Vec<_>>();
        if !take.is_empty() {
            parts.extend(take);
        } else {
            let first = stack.lines().next().unwrap_or("").trim();
            if !first.is_empty() {
                parts.push(first.to_string());
            }
        }
    }
    let text = parts.join("\n");
    if text.chars().count() > 2000 {
        let mut out: String = text.chars().take(1999).collect();
        out.push('…');
        out
    } else {
        text
    }
}

/// Length used when choosing the representative (shorter clean stack wins).
pub fn stack_weight(raw: &RawFailure) -> usize {
    raw.stack.as_deref().map(|s| s.len()).unwrap_or(usize::MAX)
}

fn normalize_frame(frame: &str) -> String {
    let mut out = normalize_text(frame);
    // Playwright / V8: (file.ts:12:34) or file.ts:12:34
    out = replace_line_columns(&out);
    out
}

fn normalize_text(input: &str) -> String {
    let mut out = input.trim().to_string();
    if out.is_empty() {
        return out;
    }
    out = replace_uuids(&out);
    out = replace_timestamps(&out);
    out = replace_addresses(&out);
    out = replace_temp_paths(&out);
    out = replace_absolute_paths(&out);
    out = replace_line_columns(&out);
    out = replace_long_numbers(&out);
    collapse_ws(&out)
}

fn collapse_ws(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn replace_uuids(input: &str) -> String {
    // 8-4-4-4-12 hex
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(len) = match_uuid(&bytes[i..]) {
            out.push_str("<UUID>");
            i += len;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn match_uuid(bytes: &[u8]) -> Option<usize> {
    // xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx
    const LEN: usize = 36;
    if bytes.len() < LEN {
        return None;
    }
    let positions_hyphen = [8usize, 13, 18, 23];
    for (idx, b) in bytes[..LEN].iter().enumerate() {
        if positions_hyphen.contains(&idx) {
            if *b != b'-' {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(LEN)
}

fn replace_timestamps(input: &str) -> String {
    // ISO-8601-ish: 2024-01-02T03:04:05(.sss)(Z|+00:00)
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(len) = match_iso_timestamp(&bytes[i..]) {
            out.push_str("<TIMESTAMP>");
            i += len;
        } else if let Some(len) = match_rfc822ish(&bytes[i..]) {
            out.push_str("<TIMESTAMP>");
            i += len;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn match_iso_timestamp(bytes: &[u8]) -> Option<usize> {
    // YYYY-MM-DD
    if bytes.len() < 10 {
        return None;
    }
    if !(bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4] == b'-'
        && bytes[5].is_ascii_digit()
        && bytes[6].is_ascii_digit()
        && bytes[7] == b'-'
        && bytes[8].is_ascii_digit()
        && bytes[9].is_ascii_digit())
    {
        return None;
    }
    let mut len = 10;
    if bytes.len() > 10 && (bytes[10] == b'T' || bytes[10] == b' ') {
        // HH:MM:SS
        if bytes.len() < 19 {
            return Some(10);
        }
        if !(bytes[11].is_ascii_digit()
            && bytes[12].is_ascii_digit()
            && bytes[13] == b':'
            && bytes[14].is_ascii_digit()
            && bytes[15].is_ascii_digit()
            && bytes[16] == b':'
            && bytes[17].is_ascii_digit()
            && bytes[18].is_ascii_digit())
        {
            return Some(10);
        }
        len = 19;
        if bytes.len() > len && bytes[len] == b'.' {
            len += 1;
            while len < bytes.len() && bytes[len].is_ascii_digit() {
                len += 1;
            }
        }
        if len < bytes.len() && (bytes[len] == b'Z' || bytes[len] == b'z') {
            len += 1;
        } else if len + 5 < bytes.len() && (bytes[len] == b'+' || bytes[len] == b'-') {
            // ±HH:MM
            if bytes[len + 1].is_ascii_digit()
                && bytes[len + 2].is_ascii_digit()
                && bytes[len + 3] == b':'
                && bytes[len + 4].is_ascii_digit()
                && bytes[len + 5].is_ascii_digit()
            {
                len += 6;
            }
        }
    }
    Some(len)
}

fn match_rfc822ish(bytes: &[u8]) -> Option<usize> {
    // 02 Jan 2024 03:04:05
    const MONTHS: &[&[u8]] = &[
        b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov",
        b"Dec",
    ];
    if bytes.len() < 20 {
        return None;
    }
    if !(bytes[0].is_ascii_digit() && bytes[1].is_ascii_digit() && bytes[2] == b' ') {
        return None;
    }
    let month = &bytes[3..6];
    if !MONTHS.contains(&month) || bytes[6] != b' ' {
        return None;
    }
    if !(bytes[7].is_ascii_digit()
        && bytes[8].is_ascii_digit()
        && bytes[9].is_ascii_digit()
        && bytes[10].is_ascii_digit()
        && bytes[11] == b' '
        && bytes[12].is_ascii_digit()
        && bytes[13].is_ascii_digit()
        && bytes[14] == b':'
        && bytes[15].is_ascii_digit()
        && bytes[16].is_ascii_digit()
        && bytes[17] == b':'
        && bytes[18].is_ascii_digit()
        && bytes[19].is_ascii_digit())
    {
        return None;
    }
    Some(20)
}

fn replace_addresses(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'0' && bytes.get(i + 1).copied() == Some(b'x') {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - (i + 2) >= 4 {
                out.push_str("<ADDR>");
                i = j;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn replace_temp_paths(input: &str) -> String {
    let lowered = input.to_ascii_lowercase();
    let mut out = input.to_string();
    for needle in ["/tmp/", "/var/folders/", "\\temp\\", "%temp%", "%tmp%"] {
        if let Some(idx) = lowered.find(needle) {
            // Replace that occurrence's path segment roughly.
            let end = input[idx..]
                .find(|c: char| c.is_whitespace() || c == ')' || c == ']' || c == '"' || c == '\'')
                .map(|n| idx + n)
                .unwrap_or(input.len());
            out.replace_range(idx..end, "<TMP>");
            return replace_temp_paths(&out);
        }
    }
    if lowered.contains("temporarydirectory") {
        out = out.replace("TemporaryDirectory", "<TMP>");
        out = out.replace("temporarydirectory", "<TMP>");
    }
    out
}

fn replace_absolute_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_abs_path_start(bytes, i) {
            let start = i;
            let mut j = i;
            while j < bytes.len() {
                let c = bytes[j] as char;
                if c.is_whitespace() || c == ')' || c == ']' || c == '"' || c == '\'' || c == '>' {
                    break;
                }
                j += 1;
            }
            let path = &input[start..j];
            let base = path
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("file");
            // Keep line/column suffix outside the path when present as :N after basename.
            out.push_str("<PATH>/");
            out.push_str(base);
            i = j;
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn is_abs_path_start(bytes: &[u8], i: usize) -> bool {
    if bytes[i] == b'/' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'.')
    {
        // Avoid matching lone `/` operators; require another slash or a longer token.
        let slice = &bytes[i..];
        return slice.iter().take(64).filter(|b| **b == b'/').count() >= 2
            || slice.windows(4).any(|w| w == b".java" || w == b".ts:" || w.starts_with(b".py"));
    }
    // Windows: C:\ or C:/
    if i + 2 < bytes.len()
        && bytes[i].is_ascii_alphabetic()
        && bytes[i + 1] == b':'
        && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
    {
        return true;
    }
    false
}

fn replace_line_columns(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' && i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || prev == b')' || prev == b']' || prev == b'"' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > i + 1 {
                    // Optional :column
                    if bytes.get(j).copied() == Some(b':') {
                        let mut k = j + 1;
                        while k < bytes.len() && bytes[k].is_ascii_digit() {
                            k += 1;
                        }
                        if k > j + 1 {
                            j = k;
                        }
                    }
                    // Only strip when followed by a boundary (end, paren, space, etc.).
                    let next_ok = bytes
                        .get(j)
                        .copied()
                        .map(|b| {
                            !b.is_ascii_alphanumeric()
                                && b != b'_'
                                && b != b'.'
                                && b != b'-'
                                && b != b'/'
                        })
                        .unwrap_or(true);
                    if next_ok {
                        out.push_str(":<LINE>");
                        i = j;
                        continue;
                    }
                }
            }
        }
        // (12:34) form
        if bytes[i] == b'(' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && bytes.get(j).copied() == Some(b':') {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                if k > j + 1 && bytes.get(k).copied() == Some(b')') {
                    out.push_str("(<LINE>)");
                    i = k + 1;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn replace_long_numbers(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j - i >= 8 {
                out.push_str("<NUM>");
            } else {
                out.push_str(&input[i..j]);
            }
            i = j;
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(ty: &str, message: &str, stack: &str) -> RawFailure {
        RawFailure {
            failure_type: Some(ty.into()),
            message: Some(message.into()),
            stack: Some(stack.into()),
            stdout: None,
            stderr: None,
        }
    }

    #[test]
    fn same_stack_with_volatile_tokens_shares_signature() {
        let a = raw(
            "AssertionError",
            "boom at 2024-05-01T12:00:00Z id=550e8400-e29b-41d4-a716-446655440000",
            "at com.example.Foo.bar(Foo.java:42)\n\tat com.example.Foo.baz(Foo.java:99)",
        );
        let b = raw(
            "AssertionError",
            "boom at 2025-01-02T08:30:11.123+00:00 id=11111111-2222-3333-4444-555555555555",
            "at com.example.Foo.bar(Foo.java:7)\n\tat com.example.Foo.baz(Foo.java:3)",
        );
        let sa = signature_from_raw(&a).unwrap();
        let sb = signature_from_raw(&b).unwrap();
        assert_eq!(sa, sb);
        assert_eq!(sa.len(), SIGNATURE_HEX_LEN);
    }

    #[test]
    fn different_errors_do_not_collapse() {
        let a = raw(
            "AssertionError",
            "expected true",
            "at com.example.LoginTest.run(LoginTest.java:10)",
        );
        let b = raw(
            "NullPointerException",
            "user was null",
            "at com.example.UserService.load(UserService.java:10)",
        );
        assert_ne!(signature_from_raw(&a), signature_from_raw(&b));
    }

    #[test]
    fn strips_hex_addresses_and_temp_paths() {
        let a = raw(
            "Error",
            "ptr 0x7fffabcdef12",
            "at worker (/tmp/build-123/src/main.ts:10:2)",
        );
        let b = raw(
            "Error",
            "ptr 0xdeadbeef00",
            "at worker (/tmp/other/src/main.ts:99:8)",
        );
        assert_eq!(signature_from_raw(&a), signature_from_raw(&b));
    }

    #[test]
    fn empty_raw_has_no_signature() {
        let raw = RawFailure {
            failure_type: None,
            message: None,
            stack: None,
            stdout: None,
            stderr: None,
        };
        assert!(signature_from_raw(&raw).is_none());
    }
}
