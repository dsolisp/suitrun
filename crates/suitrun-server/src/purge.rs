//! Hourly worker purge: expired sessions, old idempotency keys, finished jobs,
//! webhook delivery audit rows, and orphan attachment files (issue #84).

use std::path::{Path, PathBuf};

use sqlx::PgPool;
use tokio::fs;

use crate::jobs::JobError;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PurgeStats {
    pub sessions: u64,
    pub idempotency_keys: u64,
    pub jobs: u64,
    pub webhook_deliveries: u64,
    pub orphan_files: u64,
}

/// Delete expired / aged rows, then remove attachment files with no DB row.
pub async fn run_purge(pool: &PgPool, attachment_dir: &Path) -> Result<PurgeStats, JobError> {
    let sessions = sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
        .execute(pool)
        .await
        .map_err(|e| JobError::retry(format!("purge sessions: {e}")))?
        .rows_affected();

    let idempotency_keys =
        sqlx::query("DELETE FROM idempotency_keys WHERE created_at < now() - interval '24 hours'")
            .execute(pool)
            .await
            .map_err(|e| JobError::retry(format!("purge idempotency_keys: {e}")))?
            .rows_affected();

    let jobs = sqlx::query(
        "DELETE FROM job_queue \
         WHERE status IN ('done', 'failed') \
           AND created_at < now() - interval '24 hours'",
    )
    .execute(pool)
    .await
    .map_err(|e| JobError::retry(format!("purge job_queue: {e}")))?
    .rows_affected();

    let webhook_deliveries = sqlx::query(
        "DELETE FROM webhook_deliveries \
         WHERE status IN ('delivered', 'failed') \
           AND updated_at < now() - interval '24 hours'",
    )
    .execute(pool)
    .await
    .map_err(|e| JobError::retry(format!("purge webhook_deliveries: {e}")))?
    .rows_affected();

    let orphan_files = clean_orphan_files(pool, attachment_dir).await?;
    Ok(PurgeStats {
        sessions,
        idempotency_keys,
        jobs,
        webhook_deliveries,
        orphan_files,
    })
}

async fn referenced_keys(pool: &PgPool) -> Result<std::collections::HashSet<String>, JobError> {
    let mut keys = std::collections::HashSet::new();
    let attach: Vec<String> = sqlx::query_scalar("SELECT storage_key FROM attachments")
        .fetch_all(pool)
        .await
        .map_err(|e| JobError::retry(format!("list attachments: {e}")))?;
    keys.extend(attach);
    let artifacts: Vec<String> = sqlx::query_scalar("SELECT storage_key FROM result_artifacts")
        .fetch_all(pool)
        .await
        .map_err(|e| JobError::retry(format!("list result_artifacts: {e}")))?;
    keys.extend(artifacts);
    Ok(keys)
}

/// Delete files under `attachment_dir` that no `attachments` / `result_artifacts` row references.
pub async fn clean_orphan_files(pool: &PgPool, attachment_dir: &Path) -> Result<u64, JobError> {
    if !attachment_dir.exists() {
        return Ok(0);
    }
    let referenced = referenced_keys(pool).await?;
    let mut removed = 0u64;
    let mut stack = vec![attachment_dir.to_path_buf()];
    let mut dirs: Vec<PathBuf> = Vec::new();

    while let Some(dir) = stack.pop() {
        let mut entries = fs::read_dir(&dir)
            .await
            .map_err(|e| JobError::retry(format!("read {}: {e}", dir.display())))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| JobError::retry(format!("readdir: {e}")))?
        {
            let path = entry.path();
            let ft = entry
                .file_type()
                .await
                .map_err(|e| JobError::retry(format!("file_type: {e}")))?;
            if ft.is_dir() {
                stack.push(path.clone());
                dirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let rel = match path.strip_prefix(attachment_dir) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            if referenced.contains(&rel) {
                continue;
            }
            match fs::remove_file(&path).await {
                Ok(()) => removed += 1,
                Err(e) => {
                    tracing::warn!(error = %e, path = %path.display(), "orphan unlink failed")
                }
            }
        }
    }

    // Deepest dirs first so parents can become empty.
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        let _ = fs::remove_dir(&dir).await;
    }
    Ok(removed)
}

/// Remove `{attachment_dir}/{project_id}` after the project row is gone.
pub async fn remove_project_attachment_dir(attachment_dir: &Path, project_id: uuid::Uuid) {
    let dir = attachment_dir.join(project_id.to_string());
    if let Err(e) = fs::remove_dir_all(&dir).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(
                error = %e,
                path = %dir.display(),
                "failed to remove project attachment dir"
            );
        }
    }
}
