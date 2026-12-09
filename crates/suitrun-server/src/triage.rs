//! Deterministic triage (issue #7): redact → fingerprint → cluster → flake.
//!
//! Normalization and redaction use static `regex` tables. Fingerprints are
//! SHA-256 prefixes via `sha2`. No LLM.

use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use uuid::Uuid;

use crate::api::RawFailure;
use crate::jobs::JobError;

const TOP_FRAMES: usize = 8;
const SIG_LEN: usize = 32;
const FLAKE_WINDOWS: &[i64] = &[30, 90, 365];

type Rule = (&'static str, &'static str);

/// Volatile tokens stripped before hashing.
const NORMALIZE: &[Rule] = &[
    (
        r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
        "<UUID>",
    ),
    (
        r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?\b",
        "<TIMESTAMP>",
    ),
    (
        r"\b\d{2} (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) \d{4} \d{2}:\d{2}:\d{2}\b",
        "<TIMESTAMP>",
    ),
    (r"\b0x[0-9a-fA-F]{4,}\b", "<ADDR>"),
    (
        r#"(?i)(?:/tmp/|/var/folders/|\\temp\\|%temp%|%tmp%)[^\s)\]"']*"#,
        "<TMP>",
    ),
    (r"(?i)\bTemporaryDirectory\b", "<TMP>"),
    (r#"(?:/(?:[^/\s:"']+)){2,}/([^/\s:"']+)"#, "<PATH>/$1"),
    (
        r#"(?i)[a-z]:[\\/](?:[^\\/\s:"']+[\\/])+([^\\/\s:"']+)"#,
        "<PATH>/$1",
    ),
    (r":\d+(?::\d+)?\b", ":<LINE>"),
    (r"\(\d+:\d+\)", "(<LINE>)"),
    (r"\b\d{8,}\b", "<NUM>"),
];

const REDACT: &[Rule] = &[
    (
        r"(?i)(authorization\s*[:=]\s*bearer\s+)\S+",
        "${1}[REDACTED]",
    ),
    (
        r"(?i)(authorization\s*[:=]\s*basic\s+)\S+",
        "${1}[REDACTED]",
    ),
    (r"(?i)\bbearer\s+[A-Za-z0-9\-._~+/]+=*", "[REDACTED]"),
    (r"(?i)\bbasic\s+[A-Za-z0-9+/]+=*", "[REDACTED]"),
    (
        r#"(?i)(\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|id[_-]?token|refresh[_-]?token|client[_-]?secret|secret[_-]?key|private[_-]?key)\s*[:=]\s*["']?)[^\s"'&,;]+"#,
        "${1}[REDACTED]",
    ),
    (r"(?i)(\bx-api-key\s*[:=]\s*)\S+", "${1}[REDACTED]"),
    (
        r"(?i)\b((?:SECRET|PASSWORD|PASSWD|TOKEN|API_KEY|ACCESS_KEY|PRIVATE_KEY|CLIENT_SECRET)[A-Z0-9_]*)\s*=\s*\S+",
        "${1}=[REDACTED]",
    ),
    (r"(?i)(://[^/\s:@]+:)[^/\s@]+(@)", "${1}[REDACTED]${2}"),
    (r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", "[REDACTED]"),
    (r"\bsk_(?:live|test)_[A-Za-z0-9]{16,}\b", "[REDACTED]"),
    (r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", "[REDACTED]"),
    (r"\bAKIA[0-9A-Z]{16}\b", "[REDACTED]"),
];

fn compile(rules: &[Rule]) -> Vec<(Regex, &'static str)> {
    rules
        .iter()
        .map(|(pat, rep)| (Regex::new(pat).expect("triage regex"), *rep))
        .collect()
}

fn normalize_rules() -> &'static [(Regex, &'static str)] {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| compile(NORMALIZE))
}

fn redact_rules() -> &'static [(Regex, &'static str)] {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| compile(REDACT))
}

pub fn normalize_text(text: &str) -> String {
    let mut out = text.trim().to_string();
    for (re, rep) in normalize_rules() {
        out = re.replace_all(&out, *rep).into_owned();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn redact_text(text: &str) -> String {
    let mut out = text.to_string();
    for (re, rep) in redact_rules() {
        out = re.replace_all(&out, *rep).into_owned();
    }
    out
}

pub fn redact_raw_failure(raw: &RawFailure) -> RawFailure {
    let map = |v: &Option<String>| v.as_ref().map(|s| redact_text(s));
    RawFailure {
        failure_type: map(&raw.failure_type),
        message: map(&raw.message),
        stack: map(&raw.stack),
        stdout: map(&raw.stdout),
        stderr: map(&raw.stderr),
    }
}

pub fn signature_from_raw(raw: &RawFailure) -> Option<String> {
    let ty = normalize_text(raw.failure_type.as_deref().unwrap_or(""));
    let msg = normalize_text(raw.message.as_deref().unwrap_or(""));
    let frames: Vec<String> = raw
        .stack
        .as_deref()
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(TOP_FRAMES)
        .map(normalize_text)
        .filter(|l| !l.is_empty())
        .collect();
    if ty.is_empty() && msg.is_empty() && frames.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !ty.is_empty() {
        parts.push(ty);
    }
    if !msg.is_empty() {
        parts.push(msg);
    }
    parts.extend(frames);
    Some(hash_canonical(&parts.join("\n")))
}

fn hash_canonical(canonical: &str) -> String {
    hex::encode(Sha256::digest(canonical.as_bytes()))[..SIG_LEN].to_string()
}

pub(crate) fn representative_text(raw: &RawFailure) -> String {
    let mut parts = Vec::new();
    if let Some(t) = raw
        .failure_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(t.to_string());
    }
    if let Some(m) = raw
        .message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(m.lines().next().unwrap_or(m).to_string());
    }
    if let Some(stack) = raw.stack.as_deref() {
        parts.extend(
            stack
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(3)
                .map(str::to_string),
        );
    }
    let text = parts.join("\n");
    if text.chars().count() > 2000 {
        format!("{}…", text.chars().take(1999).collect::<String>())
    } else {
        text
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FlakeStats {
    pub is_flaky_candidate: bool,
    pub consistently_failing: bool,
    pub strong_signal: bool,
    pub window_days: Option<i64>,
    pub pass_count: i64,
    pub fail_count: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Hist {
    status: String,
    commit_sha: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct HistRow {
    case_id: Uuid,
    status: String,
    commit_sha: Option<String>,
    created_at: DateTime<Utc>,
}

fn compute_flake(rows: &[Hist], now: DateTime<Utc>) -> FlakeStats {
    let mut by_commit: HashMap<&str, (bool, bool)> = HashMap::new();
    for r in rows {
        let Some(c) = r
            .commit_sha
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let e = by_commit.entry(c).or_default();
        match r.status.as_str() {
            "passed" => e.0 = true,
            "failed" | "quarantined" => e.1 = true,
            _ => {}
        }
    }
    let strong = by_commit.values().any(|(p, f)| *p && *f);

    let (window_days, window) = FLAKE_WINDOWS
        .iter()
        .find_map(|&days| {
            let start = now - Duration::days(days);
            let w: Vec<_> = rows.iter().filter(|r| r.created_at >= start).collect();
            (!w.is_empty()).then_some((days, w))
        })
        .unwrap_or_else(|| (*FLAKE_WINDOWS.last().unwrap(), rows.iter().collect()));

    let pass = window.iter().filter(|r| r.status == "passed").count() as i64;
    let fail = window
        .iter()
        .filter(|r| r.status == "failed" || r.status == "quarantined")
        .count() as i64;
    let consistently_failing = fail > 0 && pass == 0;
    let mixed = pass > 0 && fail > 0;
    FlakeStats {
        is_flaky_candidate: (strong || mixed) && !consistently_failing,
        consistently_failing,
        strong_signal: strong,
        window_days: Some(window_days),
        pass_count: pass,
        fail_count: fail,
    }
}

/// One history query for every case (`= ANY($ids)`), then flake in memory.
/// Memory is bounded by `case_ids.len() × 2000` history rows.
async fn flake_for_cases(
    pool: &PgPool,
    project_id: Uuid,
    case_ids: &[Uuid],
    now: DateTime<Utc>,
) -> Result<HashMap<Uuid, FlakeStats>, sqlx::Error> {
    if case_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let rows: Vec<HistRow> = sqlx::query_as(
        r#"
        SELECT case_id, status, commit_sha, created_at
        FROM (
            SELECT t.case_id, r.status, r.commit_sha, r.created_at,
                   ROW_NUMBER() OVER (
                       PARTITION BY t.case_id ORDER BY r.created_at DESC
                   ) AS rn
            FROM results r
            JOIN tests t ON t.id = r.test_id
            JOIN runs run ON run.id = t.run_id
            WHERE run.project_id = $1
              AND t.case_id = ANY($2)
              AND r.status IN ('passed', 'failed', 'quarantined')
        ) ranked
        WHERE rn <= 2000
        ORDER BY case_id, created_at DESC
        "#,
    )
    .bind(project_id)
    .bind(case_ids)
    .fetch_all(pool)
    .await?;

    let mut by_case: HashMap<Uuid, Vec<Hist>> = HashMap::new();
    for row in rows {
        by_case.entry(row.case_id).or_default().push(Hist {
            status: row.status,
            commit_sha: row.commit_sha,
            created_at: row.created_at,
        });
    }
    Ok(by_case
        .into_iter()
        .map(|(case_id, hist)| (case_id, compute_flake(&hist, now)))
        .collect())
}

/// Cluster a run's failures and write flake_stats. Idempotent for a run.
pub async fn triage_run(pool: &PgPool, run_id: Uuid) -> Result<(), JobError> {
    let project_id: Option<Uuid> = sqlx::query_scalar("SELECT project_id FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| JobError::retry(format!("load run: {e}")))?;
    let Some(project_id) = project_id else {
        return Err(JobError::permanent(format!(
            "triage run {run_id} does not exist"
        )));
    };

    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        case_id: Uuid,
        raw_failure: Option<Value>,
    }

    let rows: Vec<Row> = sqlx::query_as(
        r#"
        SELECT r.id, t.case_id, r.raw_failure
        FROM results r JOIN tests t ON t.id = r.test_id
        WHERE t.run_id = $1 AND r.status IN ('failed', 'quarantined')
        ORDER BY r.created_at, r.id
        "#,
    )
    .bind(run_id)
    .fetch_all(pool)
    .await
    .map_err(|e| JobError::retry(format!("load failures: {e}")))?;

    let now = Utc::now();
    struct Member {
        id: Uuid,
        signature: String,
        text: String,
        weight: usize,
        flake: FlakeStats,
    }

    let mut case_ids: Vec<Uuid> = rows.iter().map(|r| r.case_id).collect();
    case_ids.sort_unstable();
    case_ids.dedup();
    let flakes = flake_for_cases(pool, project_id, &case_ids, now)
        .await
        .map_err(|e| JobError::retry(format!("flake: {e}")))?;

    let mut members = Vec::with_capacity(rows.len());
    for row in rows {
        let raw: RawFailure = match row.raw_failure {
            Some(v) if !v.is_null() => serde_json::from_value(v)
                .map_err(|e| JobError::retry(format!("raw_failure {}: {e}", row.id)))?,
            _ => RawFailure {
                failure_type: None,
                message: None,
                stack: None,
                stdout: None,
                stderr: None,
            },
        };
        let signature = signature_from_raw(&raw)
            .unwrap_or_else(|| hash_canonical(&format!("result:{}", row.id)));
        let flake = flakes
            .get(&row.case_id)
            .cloned()
            .unwrap_or_else(|| compute_flake(&[], now));
        members.push(Member {
            id: row.id,
            signature,
            text: representative_text(&raw),
            weight: raw.stack.as_deref().map_or(usize::MAX, str::len),
            flake,
        });
    }

    let mut groups: BTreeMap<String, Vec<&Member>> = BTreeMap::new();
    for m in &members {
        groups.entry(m.signature.clone()).or_default().push(m);
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| JobError::retry(format!("begin: {e}")))?;

    for m in &members {
        sqlx::query("UPDATE results SET error_signature = $2 WHERE id = $1")
            .bind(m.id)
            .bind(&m.signature)
            .execute(&mut *tx)
            .await
            .map_err(|e| JobError::retry(format!("signature: {e}")))?;
    }

    // Upsert by (run_id, signature) so human labels/defects/quarantine stay attached.
    // Clear members first so UNIQUE(result_id) allows reassignment across signatures.
    sqlx::query(
        r#"
        DELETE FROM result_cluster_members
        WHERE cluster_id IN (SELECT id FROM result_clusters WHERE run_id = $1)
        "#,
    )
    .bind(run_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| JobError::retry(format!("clear members: {e}")))?;

    let signatures: Vec<String> = groups.keys().cloned().collect();
    sqlx::query(
        r#"
        DELETE FROM result_clusters
        WHERE run_id = $1 AND NOT (signature = ANY($2::text[]))
        "#,
    )
    .bind(run_id)
    .bind(&signatures)
    .execute(&mut *tx)
    .await
    .map_err(|e| JobError::retry(format!("prune clusters: {e}")))?;

    let mut cluster_count = 0usize;
    for (signature, group) in groups {
        let rep = group.iter().min_by_key(|m| (m.weight, m.id)).unwrap();
        let any_flaky = group.iter().any(|m| m.flake.is_flaky_candidate);
        let flake = FlakeStats {
            is_flaky_candidate: any_flaky,
            consistently_failing: group.iter().all(|m| m.flake.consistently_failing) && !any_flaky,
            strong_signal: group.iter().any(|m| m.flake.strong_signal),
            window_days: group.iter().filter_map(|m| m.flake.window_days).min(),
            pass_count: group.iter().map(|m| m.flake.pass_count).sum(),
            fail_count: group.iter().map(|m| m.flake.fail_count).sum(),
        };
        let cluster_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO result_clusters (
                run_id, project_id, signature, size,
                representative_result_id, representative_text, flake_stats
            ) VALUES ($1,$2,$3,$4,$5,$6,$7)
            ON CONFLICT (run_id, signature) DO UPDATE SET
                size = EXCLUDED.size,
                representative_result_id = EXCLUDED.representative_result_id,
                representative_text = EXCLUDED.representative_text,
                flake_stats = EXCLUDED.flake_stats
            RETURNING id
            "#,
        )
        .bind(run_id)
        .bind(project_id)
        .bind(&signature)
        .bind(group.len() as i32)
        .bind(rep.id)
        .bind(&rep.text)
        .bind(sqlx::types::Json(&flake))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| JobError::retry(format!("upsert cluster: {e}")))?;

        for m in &group {
            sqlx::query(
                "INSERT INTO result_cluster_members (cluster_id, result_id) VALUES ($1, $2)",
            )
            .bind(cluster_id)
            .bind(m.id)
            .execute(&mut *tx)
            .await
            .map_err(|e| JobError::retry(format!("member: {e}")))?;
        }
        cluster_count += 1;
    }

    crate::audit::insert_event(
        &mut *tx,
        None,
        "triage.clustered",
        "run",
        run_id,
        Some(project_id),
        json!({ "run_id": run_id, "cluster_count": cluster_count }),
    )
    .await
    .map_err(|e| JobError::retry(format!("audit: {e}")))?;

    tx.commit()
        .await
        .map_err(|e| JobError::retry(format!("commit: {e}")))?;
    Ok(())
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
    fn normalize_table() {
        let cases = [
            (
                "id=550e8400-e29b-41d4-a716-446655440000 at 2024-05-01T12:00:00Z",
                "id=<UUID> at <TIMESTAMP>",
            ),
            ("ptr 0x7fffabcdef12", "ptr <ADDR>"),
            ("at Foo.bar(Foo.java:42)", "at Foo.bar(Foo.java:<LINE>)"),
            ("/tmp/build-1/src/main.ts", "<TMP>"),
            ("count 12345678", "count <NUM>"),
        ];
        for (input, want) in cases {
            assert_eq!(normalize_text(input), want, "input={input}");
        }
    }

    #[test]
    fn redact_table() {
        let cases = [
            (
                "Authorization: Bearer abc.def",
                "Authorization: Bearer [REDACTED]",
            ),
            ("TOKEN=shh", "TOKEN=[REDACTED]"),
            (
                "https://user:s3cret@ex.com",
                "https://user:[REDACTED]@ex.com",
            ),
            ("ghp_abcdefghijklmnopqrstuvwx", "[REDACTED]"),
            ("plain AssertionError", "plain AssertionError"),
        ];
        for (input, want) in cases {
            assert_eq!(redact_text(input), want, "input={input}");
        }
    }

    #[test]
    fn fingerprints_collapse_volatile_tokens_only() {
        let a = raw(
            "AssertionError",
            "boom at 2024-05-01T12:00:00Z id=550e8400-e29b-41d4-a716-446655440000",
            "at com.example.Foo.bar(Foo.java:42)\nat com.example.Foo.baz(Foo.java:99)",
        );
        let b = raw(
            "AssertionError",
            "boom at 2025-01-02T08:30:11.123+00:00 id=11111111-2222-3333-4444-555555555555",
            "at com.example.Foo.bar(Foo.java:7)\nat com.example.Foo.baz(Foo.java:3)",
        );
        let c = raw(
            "NullPointerException",
            "user was null",
            "at com.example.UserService.load(UserService.java:10)",
        );
        assert_eq!(signature_from_raw(&a), signature_from_raw(&b));
        assert_ne!(signature_from_raw(&a), signature_from_raw(&c));
    }

    #[test]
    fn flake_table() {
        let now = Utc::now();
        let hist = |status: &str, commit: Option<&str>, days: i64| Hist {
            status: status.into(),
            commit_sha: commit.map(str::to_string),
            created_at: now - Duration::days(days),
        };
        let mix = [
            hist("passed", Some("abc"), 1),
            hist("failed", Some("abc"), 2),
        ];
        let red = [hist("failed", Some("c1"), 1), hist("failed", Some("c2"), 2)];
        let s = compute_flake(&mix, now);
        assert!(s.is_flaky_candidate && s.strong_signal && !s.consistently_failing);
        let s = compute_flake(&red, now);
        assert!(s.consistently_failing && !s.is_flaky_candidate);
    }
}

#[cfg(test)]
mod flake_history_query {
    use super::flake_for_cases;
    use crate::test_support::{auth, boot, seed_run_with_cases, send, with_sqlx_count};
    use axum::http::StatusCode;

    #[tokio::test(flavor = "current_thread")]
    async fn triage_flake_history_is_one_query() {
        use futures::FutureExt;
        let db = crate::test_db::TestDb::new().await;
        let pool = db.pool.clone();
        let dir = db.attachment_dir.clone();
        let result = std::panic::AssertUnwindSafe(async move {
            let (_s, app, token) = boot(pool.clone(), &dir, Default::default()).await;
            async fn seed(
                app: &axum::Router,
                token: &str,
                n: usize,
            ) -> (uuid::Uuid, Vec<uuid::Uuid>) {
                let titles: Vec<_> = (0..n).map(|i| format!("c{i}")).collect();
                let refs: Vec<_> = titles.iter().map(|s| s.as_str()).collect();
                let fx = seed_run_with_cases(app, token, &refs).await;
                for c in &fx.cases {
                    let body =
                        r#"{"status":"failed","raw_failure":{"message":"x","stack":"at A.java:1"}}"#;
                    assert_eq!(
                        send(
                            app,
                            auth(
                                "POST",
                                &format!("/tests/{}/results", c.test_id),
                                token,
                                Some(body),
                            ),
                        )
                        .await
                        .0,
                        StatusCode::CREATED
                    );
                }
                (
                    fx.project_id,
                    fx.cases.iter().map(|c| c.case_id).collect(),
                )
            }
            let (p2, ids2) = seed(&app, &token, 2).await;
            let (p8, ids8) = seed(&app, &token, 8).await;
            let now = chrono::Utc::now();
            let d2 = with_sqlx_count(|| async {
                flake_for_cases(&pool, p2, &ids2, now).await.unwrap()
            })
            .await
            .1;
            let d8 = with_sqlx_count(|| async {
                flake_for_cases(&pool, p8, &ids8, now).await.unwrap()
            })
            .await
            .1;
            assert_eq!(d2, 1, "flake history must be one statement, got {d2}");
            assert_eq!(d2, d8, "history query count must not scale with cases");
        })
        .catch_unwind()
        .await;
        db.cleanup().await;
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}
