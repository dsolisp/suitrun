//! CI token scopes and how they map onto role permissions.

pub const CANONICAL_SCOPES: &[&str] = &[
    "cases.read",
    "cases.write",
    "runs.write",
    "results.write",
    "attachments.write",
    "admin",
];

/// Normalize a user-supplied scope string to a canonical scope (if known).
pub fn normalize_scope(raw: &str) -> String {
    match raw.trim() {
        "cases.view" => "cases.read".into(),
        "cases.edit" => "cases.write".into(),
        "runs.manage" | "runs.execute" => "runs.write".into(),
        "results.edit" => "results.write".into(),
        other => other.to_string(),
    }
}

/// Whether a token scope grants a required permission string.
pub fn scope_grants(scope: &str, permission: &str) -> bool {
    if scope == "admin" || scope == "api" {
        return true;
    }
    if scope == permission {
        return true;
    }
    match scope {
        "cases.read" => matches!(permission, "cases.view" | "reports.view"),
        "cases.write" => {
            matches!(
                permission,
                "cases.view" | "cases.edit" | "reports.view"
            )
        }
        "runs.write" => matches!(
            permission,
            "cases.view" | "runs.manage" | "runs.execute" | "reports.view"
        ),
        "results.write" => matches!(
            permission,
            "cases.view" | "results.edit" | "runs.execute" | "reports.view"
        ),
        "attachments.write" => matches!(
            permission,
            "cases.view" | "cases.edit" | "results.edit"
        ),
        _ => false,
    }
}

/// Permissions the caller may grant as scopes (role perms + canonical aliases).
pub fn allowed_scopes_for_permissions(permissions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if permissions.iter().any(|p| p == "admin") {
        return CANONICAL_SCOPES.iter().map(|s| (*s).to_string()).collect();
    }
    for scope in CANONICAL_SCOPES {
        let ok = match *scope {
            "cases.read" => permissions.iter().any(|p| p == "cases.view"),
            "cases.write" => permissions.iter().any(|p| p == "cases.edit"),
            "runs.write" => permissions
                .iter()
                .any(|p| p == "runs.manage" || p == "runs.execute"),
            "results.write" => permissions.iter().any(|p| p == "results.edit"),
            "attachments.write" => permissions
                .iter()
                .any(|p| p == "cases.edit" || p == "results.edit"),
            "admin" => false,
            _ => false,
        };
        if ok {
            out.push((*scope).to_string());
        }
    }
    out
}

pub fn validate_requested_scopes(
    requested: &[String],
    permissions: &[String],
) -> Result<Vec<String>, String> {
    let allowed = allowed_scopes_for_permissions(permissions);
    let mut normalized = Vec::new();
    for raw in requested {
        let scope = normalize_scope(raw);
        if !CANONICAL_SCOPES.contains(&scope.as_str()) && scope != "api" {
            return Err(format!("unknown scope: {scope}"));
        }
        if scope == "api" {
            // legacy catch-all → expand to all allowed
            return Ok(allowed);
        }
        if !allowed.iter().any(|a| a == &scope)
            && !permissions.iter().any(|p| p == "admin")
        {
            return Err(format!("scope not permitted: {scope}"));
        }
        if !normalized.contains(&scope) {
            normalized.push(scope);
        }
    }
    if normalized.is_empty() {
        return Err("at least one scope is required".into());
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_write_allows_results_edit() {
        assert!(scope_grants("results.write", "results.edit"));
        assert!(!scope_grants("results.write", "project.manage"));
    }

    #[test]
    fn validates_subset_of_role() {
        let perms = vec!["cases.view".into(), "results.edit".into()];
        let scopes =
            validate_requested_scopes(&["results.write".into()], &perms).unwrap();
        assert_eq!(scopes, vec!["results.write".to_string()]);
        assert!(validate_requested_scopes(&["admin".into()], &perms).is_err());
    }
}
