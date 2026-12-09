//! Hourly worker purge: expired sessions, old idempotency keys, finished jobs,
//! webhook delivery audit rows, and orphan attachment files (issue #84).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sqlx::PgPool;
use tokio::fs;

use crate::jobs::JobError;

/// Skip files/dirs newer than this so in-flight `store_bytes` uploads are not deleted.
const ORPHAN_GRACE: Duration = Duration::from_secs(3600);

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

fn older_than_grace(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified)
        .map(|age| age >= ORPHAN_GRACE)
        .unwrap_or(true)
}

/// Delete files under `attachment_dir` that no row references and are older than [`ORPHAN_GRACE`].
pub async fn clean_orphan_files(pool: &PgPool, attachment_dir: &Path) -> Result<u64, JobError> {
    if !attachment_dir.exists() {
        return Ok(0);
    }
    let now = SystemTime::now();
    let mut removed = 0u64;
    let mut stack = vec![attachment_dir.to_path_buf()];
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();

    while let Some(dir) = stack.pop() {
        let mut entries = match fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(JobError::retry(format!("read {}: {e}", dir.display())));
            }
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(e)) => e,
                Ok(None) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(JobError::retry(format!("readdir: {e}"))),
            };
            let path = entry.path();
            let meta = match entry.metadata().await {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(JobError::retry(format!("metadata: {e}"))),
            };
            if meta.is_dir() {
                stack.push(path.clone());
                dirs.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if !older_than_grace(modified, now) {
                continue;
            }
            let rel = match path.strip_prefix(attachment_dir) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            candidates.push((path, rel));
        }
    }

    // Snapshot references after the age filter so in-flight inserts are less likely to race.
    let referenced = referenced_keys(pool).await?;
    for (path, rel) in candidates {
        if referenced.contains(&rel) {
            continue;
        }
        match fs::remove_file(&path).await {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "orphan unlink failed")
            }
        }
    }

    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        let meta = match fs::metadata(&dir).await {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => continue,
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if !older_than_grace(modified, now) {
            continue;
        }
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

#[cfg(test)]
pub(crate) fn orphan_grace() -> Duration {
    ORPHAN_GRACE
}
