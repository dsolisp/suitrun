//! Small shared string helpers.

/// Truncate to at most `max` Unicode scalars, appending `…` when shortened.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Truncate escaped Slack text without slicing an HTML entity mid-way.
/// Assumes `s` may already contain `&amp;` / `&lt;` / `&gt;`.
pub fn truncate_slack_escaped(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    if let Some(amp) = out.rfind('&') {
        if !out[amp..].contains(';') {
            out.truncate(amp);
        }
    }
    // Ensure room for the ellipsis after any entity backtrack.
    while out.chars().count() >= max {
        out.pop();
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_chars_exact_cap() {
        let long = "y".repeat(4500);
        let t = truncate_chars(&long, 4000);
        assert_eq!(t.chars().count(), 4000);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn truncate_slack_escaped_does_not_break_entity() {
        // Expand past the cap with entities, then re-cap.
        let raw = format!("{}&<>", "x".repeat(2990));
        let escaped = raw
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        assert!(escaped.chars().count() > 3000);
        let t = truncate_slack_escaped(&escaped, 3000);
        assert_eq!(t.chars().count(), 3000);
        assert!(t.ends_with('…'));
        assert!(!t.ends_with("&amp"));
        assert!(!t.ends_with("&lt"));
        assert!(!t.ends_with("&gt"));
    }
}
