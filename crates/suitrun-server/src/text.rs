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
    fn truncate_slack_escaped_plain_text_exact_cap() {
        // No entity at the cut: catches take(max) off-by-one (would yield 3001).
        let plain = "x".repeat(3500);
        let t = truncate_slack_escaped(&plain, 3000);
        assert_eq!(t, format!("{}…", "x".repeat(2999)));
        assert_eq!(t.chars().count(), 3000);
    }

    #[test]
    fn truncate_slack_escaped_cuts_before_split_entity() {
        // take(11) lands on `&` of `&amp;` → backtrack, then ellipsis.
        assert_eq!(
            truncate_slack_escaped("1234567890&amp;EXTRA", 12),
            "1234567890…"
        );

        let escaped = format!("{}&amp;", "x".repeat(2996));
        assert_eq!(escaped.chars().count(), 3001);
        let t = truncate_slack_escaped(&escaped, 3000);
        assert_eq!(t, format!("{}…", "x".repeat(2996)));
        assert_eq!(t.chars().count(), 2997);
        assert!(t.chars().count() <= 3000);
        assert!(!t.contains('&'));
    }
}
