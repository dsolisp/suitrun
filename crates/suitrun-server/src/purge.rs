//! Hourly worker purge: expired sessions, old idempotency keys, finished jobs,
//! webhook delivery audit rows, and orphan attachment files (issue #84).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use sqlx::PgPool;
use tokio::fs;

/// Skip files/dirs newer than this so in-flight `store_bytes` uploads are not deleted.
pub(crate) const ORPHAN_GRACE: Duration = Duration::from_secs(3600);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PurgeStats {
    pub sessions: u64,
    pub idempotency_keys: u64,
    pub jobs: u64,
    pub webhook_deliveries: u64,
    pub orphan_files: u64,
}

/// Delete expired / aged rows, then remove attachment files with no DB row.
pub async fn run_purge(pool: &PgPool, attachment_dir: &Path) -> Result<PurgeStats> {
    let sessions = sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
        .execute(pool)
        .await
        .context("purge sessions")?
        .rows_affected();

    let idempotency_keys =
        sqlx::query("DELETE FROM idempotency_keys WHERE created_at < now() - interval '24 hours'")
            .execute(pool)
            .await
            .context("purge idempotency_keys")?
            .rows_affected();

    let jobs = sqlx::query(
        "DELETE FROM job_queue \
         WHERE status IN ('done', 'failed') \
           AND created_at < now() - interval '24 hours'",
    )
    .execute(pool)
    .await
    .context("purge job_queue")?
    .rows_affected();

    let webhook_deliveries = sqlx::query(
        "DELETE FROM webhook_deliveries \
         WHERE status IN ('delivered', 'failed') \
           AND updated_at < now() - interval '24 hours'",
    )
    .execute(pool)
    .await
    .context("purge webhook_deliveries")?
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

async fn referenced_keys(pool: &PgPool) -> Result<std::collections::HashSet<String>> {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT storage_key FROM attachments \
         UNION \
         SELECT storage_key FROM result_artifacts",
    )
    .fetch_all(pool)
    .await
    .context("list referenced storage keys")?;
    Ok(keys.into_iter().collect())
}

fn older_than_grace(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified)
        .map(|age| age >= ORPHAN_GRACE)
        .unwrap_or(true)
}

/// True when an I/O error is a vanished path (skip and continue).
pub(crate) fn io_not_found(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
}

/// Delete files under `attachment_dir` that no row references and are older than [`ORPHAN_GRACE`].
pub(crate) async fn clean_orphan_files(pool: &PgPool, attachment_dir: &Path) -> Result<u64> {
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
            Err(e) if io_not_found(&e) => continue,
            Err(e) => {
                return Err(e).with_context(|| format!("read {}", dir.display()));
            }
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(e)) => e,
                Ok(None) => break,
                Err(e) if io_not_found(&e) => break,
                Err(e) => return Err(e).context("readdir"),
            };
            let path = entry.path();
            let meta = match entry.metadata().await {
                Ok(m) => m,
                Err(e) if io_not_found(&e) => continue,
                Err(e) => return Err(e).context("metadata"),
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
            let Some(rel) = path
                .strip_prefix(attachment_dir)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
            else {
                continue;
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
            Err(e) if io_not_found(&e) => {}
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "orphan unlink failed")
            }
        }
    }

    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        let meta = match fs::metadata(&dir).await {
            Ok(m) => m,
            Err(e) if io_not_found(&e) => continue,
            Err(_) => continue,
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if !older_than_grace(modified, now) {
            continue;
        }
        match fs::remove_dir(&dir).await {
            Ok(()) => {}
            Err(e) if io_not_found(&e) => {}
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
            Err(e) => {
                tracing::warn!(error = %e, path = %dir.display(), "orphan rmdir failed")
            }
        }
    }
    Ok(removed)
}

/// Remove `{attachment_dir}/{project_id}` after the project row is gone.
pub(crate) async fn remove_project_attachment_dir(attachment_dir: &Path, project_id: uuid::Uuid) {
    let dir = attachment_dir.join(project_id.to_string());
    if let Err(e) = fs::remove_dir_all(&dir).await {
        if !io_not_found(&e) {
            tracing::warn!(
                error = %e,
                path = %dir.display(),
                "failed to remove project attachment dir"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::io_not_found;

    #[test]
    fn not_found_is_skippable() {
        let err = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        assert!(io_not_found(&err));
        let other = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "nope");
        assert!(!io_not_found(&other));
    }
}
