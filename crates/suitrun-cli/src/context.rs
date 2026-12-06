//! CI commit, branch, environment, and job attempt.

use anyhow::{bail, Context, Result};

use crate::model::CiContext;

#[derive(Debug, Clone, Default)]
pub struct ContextFlags {
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub env_name: Option<String>,
    pub attempt: Option<i32>,
}

pub fn resolve_context_from_env(flags: &ContextFlags) -> Result<CiContext> {
    resolve_context(flags, |key| std::env::var(key).ok())
}

pub fn resolve_context(
    flags: &ContextFlags,
    env: impl Fn(&str) -> Option<String>,
) -> Result<CiContext> {
    let commit_sha = first_nonempty([
        flags.commit_sha.clone(),
        env("GITHUB_SHA"),
        env("CI_COMMIT_SHA"),
        env("GIT_COMMIT"),
    ]);
    let branch = first_nonempty([
        flags.branch.clone(),
        env("GITHUB_REF_NAME"),
        env("CI_COMMIT_REF_NAME"),
        env("GIT_BRANCH"),
    ])
    .map(|value| normalize_branch(&value));
    let env_name = first_nonempty([
        flags.env_name.clone(),
        env("SUITRUN_ENV"),
        env("GITHUB_ENVIRONMENT"),
        env("CI_ENVIRONMENT_NAME"),
    ]);
    let attempt = if let Some(attempt) = flags.attempt {
        validate_attempt(attempt)?;
        Some(attempt)
    } else if let Some(raw) = env("GITHUB_RUN_ATTEMPT") {
        let raw = raw.trim();
        if raw.is_empty() {
            None
        } else {
            Some(parse_attempt(raw).context("GITHUB_RUN_ATTEMPT")?)
        }
    } else {
        None
    };
    Ok(CiContext {
        env: env_name,
        commit_sha,
        branch,
        attempt,
    })
}

fn first_nonempty(values: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    values.into_iter().find_map(|value| {
        value
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    })
}

fn normalize_branch(value: &str) -> String {
    value
        .trim()
        .strip_prefix("refs/heads/")
        .or_else(|| value.trim().strip_prefix("refs/tags/"))
        .unwrap_or(value.trim())
        .to_string()
}

fn validate_attempt(attempt: i32) -> Result<()> {
    if attempt < 0 {
        bail!("attempt must be zero or a positive integer");
    }
    Ok(())
}

fn parse_attempt(raw: &str) -> Result<i32> {
    let attempt: i32 = raw.trim().parse().context("attempt must be an integer")?;
    validate_attempt(attempt)?;
    Ok(attempt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup<'a>(map: &'a HashMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + 'a {
        |key| map.get(key).map(|value| (*value).to_string())
    }

    #[test]
    fn flags_override_ci_env_and_branch_prefixes_are_stripped() {
        let mut env = HashMap::new();
        env.insert("GITHUB_SHA", "from-gha");
        env.insert("GITHUB_REF_NAME", "refs/heads/feature");
        env.insert("GITHUB_RUN_ATTEMPT", "4");
        env.insert("SUITRUN_ENV", "from-env");
        let flags = ContextFlags {
            commit_sha: Some("abc".into()),
            branch: Some("refs/heads/main".into()),
            env_name: Some("ci".into()),
            attempt: Some(2),
        };
        let ctx = resolve_context(&flags, lookup(&env)).unwrap();
        assert_eq!(ctx.commit_sha.as_deref(), Some("abc"));
        assert_eq!(ctx.branch.as_deref(), Some("main"));
        assert_eq!(ctx.env.as_deref(), Some("ci"));
        assert_eq!(ctx.attempt, Some(2));
    }

    #[test]
    fn falls_through_github_gitlab_and_git_vars() {
        let mut env = HashMap::new();
        env.insert("GITHUB_SHA", " ");
        env.insert("CI_COMMIT_SHA", "gitlab-sha");
        env.insert("CI_COMMIT_REF_NAME", "release");
        env.insert("CI_ENVIRONMENT_NAME", "staging");
        env.insert("GITHUB_RUN_ATTEMPT", "1");
        let ctx = resolve_context(&ContextFlags::default(), lookup(&env)).unwrap();
        assert_eq!(ctx.commit_sha.as_deref(), Some("gitlab-sha"));
        assert_eq!(ctx.branch.as_deref(), Some("release"));
        assert_eq!(ctx.env.as_deref(), Some("staging"));
        assert_eq!(ctx.attempt, Some(1));
    }

    #[test]
    fn negative_attempt_is_rejected() {
        let flags = ContextFlags {
            attempt: Some(-1),
            ..ContextFlags::default()
        };
        let err = resolve_context(&flags, |_| None).unwrap_err();
        assert!(err.to_string().contains("attempt"));
    }
}
