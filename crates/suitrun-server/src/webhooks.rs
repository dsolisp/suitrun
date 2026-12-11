use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use url::Host;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    jobs::{self, job_transition, JobContext, JobError},
    state::{self, AppState},
    text::{truncate_chars, truncate_slack_escaped},
};

#[cfg(test)]
mod ssrf_test_override {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    static TEST_ALLOW_PRIVATE_WEBHOOKS: AtomicBool = AtomicBool::new(false);

    fn ssrf_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn lock_ssrf() -> MutexGuard<'static, ()> {
        ssrf_test_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// RAII guard that lets webhook delivery hit a local mock listener in tests.
    /// Holds a process-wide lock so parallel tests cannot race the override flag.
    pub struct AllowPrivateWebhooks {
        _guard: MutexGuard<'static, ()>,
    }

    impl AllowPrivateWebhooks {
        pub fn enter() -> Self {
            let guard = lock_ssrf();
            TEST_ALLOW_PRIVATE_WEBHOOKS.store(true, Ordering::SeqCst);
            Self { _guard: guard }
        }
    }

    impl Drop for AllowPrivateWebhooks {
        fn drop(&mut self) {
            TEST_ALLOW_PRIVATE_WEBHOOKS.store(false, Ordering::SeqCst);
        }
    }

    /// Hold the SSRF test lock without enabling private URLs (negative cases).
    pub struct DenyPrivateWebhooks {
        _guard: MutexGuard<'static, ()>,
    }

    impl DenyPrivateWebhooks {
        pub fn enter() -> Self {
            let guard = lock_ssrf();
            TEST_ALLOW_PRIVATE_WEBHOOKS.store(false, Ordering::SeqCst);
            Self { _guard: guard }
        }
    }

    pub(super) fn test_allow_private() -> bool {
        TEST_ALLOW_PRIVATE_WEBHOOKS.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
pub use ssrf_test_override::{AllowPrivateWebhooks, DenyPrivateWebhooks};

#[cfg(test)]
fn test_allow_private() -> bool {
    ssrf_test_override::test_allow_private()
}

#[cfg(not(test))]
fn test_allow_private() -> bool {
    false
}

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Deserialize)]
struct DeliveryPayload {
    webhook_id: Uuid,
    delivery_id: Uuid,
    event: String,
    body: Value,
}

pub fn sign_payload(secret: &str, body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

fn is_blocked_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        // CGNAT 100.64.0.0/10
        || (o[0] == 100 && o[1] >= 64 && o[1] <= 127)
        // IETF protocol assignments 192.0.0.0/24
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        // Benchmarking 198.18.0.0/15
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        // Reserved 240.0.0.0/4
        || o[0] >= 240
}

/// Extract IPv4 embedded in mapped, compatible, NAT64, 6to4, or SIIT forms.
fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    if let Some(v4) = v6.to_ipv4() {
        return Some(v4);
    }
    let s = v6.segments();
    // NAT64 well-known prefix 64:ff9b::/96
    if s[0] == 0x64 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 {
        return Some(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    // NAT64 64:ff9b:1::/48 — RFC 6052: o0–o1 in s[3], u (zero) is high byte of s[4],
    // o2 = low byte of s[4], o3 = high byte of s[5].
    if s[0] == 0x64 && s[1] == 0xff9b && s[2] == 0x1 {
        return Some(Ipv4Addr::new(
            (s[3] >> 8) as u8,
            s[3] as u8,
            (s[4] & 0xff) as u8,
            (s[5] >> 8) as u8,
        ));
    }
    // 6to4 2002::/16
    if s[0] == 0x2002 {
        return Some(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    // SIIT IPv4-translated ::ffff:0:0:0/96
    if s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0xffff && s[5] == 0 {
        return Some(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    None
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            // ::1 before to_ipv4(): it is also IPv4-compatible (::0.0.0.1).
            if v6.is_loopback()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_unspecified()
                || v6.is_multicast()
            {
                return true;
            }
            let s = v6.segments();
            // Deprecated site-local fec0::/10
            if s[0] & 0xffc0 == 0xfec0 {
                return true;
            }
            if let Some(v4) = embedded_ipv4(v6) {
                return is_blocked_v4(v4);
            }
            false
        }
    }
}

fn validate_resolved(addrs: &[SocketAddr]) -> Result<(), String> {
    if addrs.is_empty() {
        return Err("webhook host resolved to no addresses".into());
    }
    if test_allow_private() {
        return Ok(());
    }
    for addr in addrs {
        if is_blocked_ip(addr.ip()) {
            return Err(format!(
                "webhook host resolves to a private or loopback address ({})",
                addr.ip()
            ));
        }
    }
    Ok(())
}

/// Base delivery client: shared timeouts, no redirects, no HTTP(S)_PROXY bypass.
fn delivery_http_builder() -> reqwest::ClientBuilder {
    state::http_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
}

fn reject_blocked_host(url: &url::Url) -> Result<(), String> {
    if test_allow_private() {
        return Ok(());
    }
    let Some(host) = url.host() else {
        return Err("webhook url requires a host".into());
    };
    let ip = match host {
        Host::Domain(name) if name.eq_ignore_ascii_case("localhost") => {
            return Err("webhook url must not target localhost".into());
        }
        Host::Domain(_) => return Ok(()),
        Host::Ipv4(v4) => IpAddr::V4(v4),
        Host::Ipv6(v6) => IpAddr::V6(v6),
    };
    if is_blocked_ip(ip) {
        Err("webhook url must not target a private or loopback address".into())
    } else {
        Ok(())
    }
}

/// Reject non-http(s) URLs and literal loopback/private destinations.
pub fn validate_webhook_url(raw: &str) -> AppResult<url::Url> {
    let url = url::Url::parse(raw)
        .map_err(|e| AppError::BadRequest(format!("invalid webhook url: {e}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(AppError::BadRequest(
            "webhook url must use http or https".into(),
        ));
    }
    reject_blocked_host(&url).map_err(AppError::BadRequest)?;
    Ok(url)
}

/// Pin every validated address so connect cannot rebind after DNS.
fn pin_addrs(
    builder: reqwest::ClientBuilder,
    host: &str,
    addrs: &[SocketAddr],
) -> Result<reqwest::ClientBuilder, JobError> {
    validate_resolved(addrs).map_err(JobError::permanent)?;
    Ok(builder.resolve_to_addrs(host, addrs))
}

/// Resolve once, reject private answers, pin every checked IP so connect cannot rebind.
async fn pinned_delivery_client(url: &url::Url) -> Result<reqwest::Client, JobError> {
    let mut builder = delivery_http_builder();

    if let Some(Host::Domain(host)) = url.host() {
        let port = url.port_or_known_default().unwrap_or(80);
        let addrs: Vec<_> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| JobError::retry(format!("dns lookup failed: {e}")))?
            .collect();
        builder = pin_addrs(builder, host, &addrs)?;
    }

    builder
        .build()
        .map_err(|e| JobError::retry(format!("http client: {e}")))
}

/// Shared SSRF-safe outbound client (webhooks + fixed-host GitHub API).
/// Literal private IPs are left to the caller to avoid (tests may use 127.0.0.1).
pub async fn outbound_http_client(url: &url::Url) -> Result<reqwest::Client, String> {
    pinned_delivery_client(url).await.map_err(|e| match e {
        JobError::Permanent(m) | JobError::Retryable(m) => m,
    })
}

fn classify_delivery_status(status: reqwest::StatusCode) -> Result<(), JobError> {
    let code = i32::from(status.as_u16());
    if status.is_success() {
        Ok(())
    } else if status.is_redirection() {
        Err(JobError::permanent(format!("HTTP redirect {code}")))
    } else {
        Err(JobError::retry(format!("HTTP {code}")))
    }
}

fn delivery_body(event: &str, payload: Value) -> Value {
    json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": payload,
    })
}

/// Validate webhook `format` (`json` | `slack` | `discord`).
pub fn validate_webhook_format(raw: &str) -> AppResult<&str> {
    match raw.trim() {
        "" | "json" => Ok("json"),
        "slack" => Ok("slack"),
        "discord" => Ok("discord"),
        other => Err(AppError::BadRequest(format!(
            "webhook format must be json, slack, or discord (got {other})"
        ))),
    }
}

const SLACK_TEXT_MAX: usize = 3_000;
const DISCORD_CONTENT_MAX: usize = 2_000;

/// Escape Slack mrkdwn specials so `<!channel>` / `&` cannot inject pings.
pub fn escape_slack_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Human-readable `by_status` (deterministic key order), e.g. `2 failed, 10 passed`.
pub fn format_by_status(by_status: &Value) -> String {
    let Some(map) = by_status.as_object() else {
        return String::new();
    };
    let mut parts: Vec<(String, i64)> = map
        .iter()
        .filter_map(|(k, v)| v.as_i64().map(|n| (k.clone(), n)))
        .filter(|(_, n)| *n != 0)
        .collect();
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    parts
        .into_iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One-line chat text for Slack/Discord. Detailed for `run.triaged` and closed
/// `run.updated`; other events get a generic line (no template language).
pub fn chat_notification_text(event: &str, body: &Value) -> String {
    let payload = body.get("payload").unwrap_or(body);
    match event {
        "run.triaged" => {
            let name = payload
                .get("run_name")
                .and_then(Value::as_str)
                .unwrap_or("run");
            let clusters = payload
                .get("cluster_count")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let new_sigs = payload
                .get("new_signature_count")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let link = payload.get("run_url").and_then(Value::as_str).unwrap_or("");
            let totals = payload
                .get("by_status")
                .map(format_by_status)
                .unwrap_or_default();
            let status_bit = if totals.is_empty() {
                String::new()
            } else {
                format!(" Statuses: {totals}.")
            };
            if link.is_empty() {
                format!(
                    "Suitrun triage finished for {name}: {clusters} clusters, {new_sigs} new signatures.{status_bit}"
                )
            } else {
                format!(
                    "Suitrun triage finished for {name}: {clusters} clusters, {new_sigs} new signatures.{status_bit} — {link}"
                )
            }
        }
        "run.updated"
            if payload
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("closed")) =>
        {
            let run_id = payload.get("run_id").and_then(Value::as_str).unwrap_or("?");
            format!("Suitrun run closed: {run_id}")
        }
        _ => format!("Suitrun event: {event}"),
    }
}

pub(crate) fn format_delivery_bytes(
    format: &str,
    event: &str,
    body: &Value,
) -> Result<Vec<u8>, String> {
    match format {
        "slack" => {
            // Escape first, then entity-safe truncate (never slices mid `&amp;`/`&lt;`/`&gt;`).
            let text = truncate_slack_escaped(
                &escape_slack_text(&chat_notification_text(event, body)),
                SLACK_TEXT_MAX,
            );
            serde_json::to_vec(&json!({ "text": text })).map_err(|e| e.to_string())
        }
        "discord" => {
            let content = truncate_chars(&chat_notification_text(event, body), DISCORD_CONTENT_MAX);
            serde_json::to_vec(&json!({
                "content": content,
                "allowed_mentions": { "parse": [] },
            }))
            .map_err(|e| e.to_string())
        }
        _ => serde_json::to_vec(body).map_err(|e| e.to_string()),
    }
}

async fn enqueue_one(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    webhook_id: Uuid,
    event: &str,
    body: &Value,
) -> AppResult<Uuid> {
    let delivery_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhook_deliveries (webhook_id, event, status, attempts)
        VALUES ($1, $2, 'pending', 0)
        RETURNING id
        "#,
    )
    .bind(webhook_id)
    .bind(event)
    .fetch_one(&mut **tx)
    .await?;
    jobs::enqueue_webhook_delivery(&mut **tx, webhook_id, delivery_id, event, body).await?;
    Ok(delivery_id)
}

/// Enqueue one durable delivery job per matching active webhook.
pub async fn enqueue_event(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payload: Value,
) -> AppResult<usize> {
    enqueue_events(pool, project_id, event, &[payload]).await
}

/// Best-effort enqueue from API request paths (result/run updates).
pub async fn enqueue_event_best_effort(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payload: Value,
) {
    enqueue_events_best_effort(pool, project_id, event, &[payload]).await;
}

/// One transaction: resolve webhooks once, then enqueue a delivery per payload.
pub async fn enqueue_events_best_effort(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payloads: &[Value],
) {
    if payloads.is_empty() {
        return;
    }
    if let Err(e) = enqueue_events(pool, project_id, event, payloads).await {
        tracing::warn!(error = %e, %event, %project_id, "failed to enqueue webhook deliveries");
    }
}

async fn enqueue_events(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payloads: &[Value],
) -> AppResult<usize> {
    if payloads.is_empty() {
        return Ok(0);
    }
    let mut tx = pool.begin().await?;
    let webhook_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id
        FROM webhooks
        WHERE project_id = $1
          AND is_active = TRUE
          AND (cardinality(events) = 0 OR $2 = ANY(events) OR '*' = ANY(events))
        "#,
    )
    .bind(project_id)
    .bind(event)
    .fetch_all(&mut *tx)
    .await?;
    if webhook_ids.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    let n = webhook_ids.len() * payloads.len();
    let mut delivery_ids = Vec::with_capacity(n);
    let mut wh_ids = Vec::with_capacity(n);
    let mut job_payloads = Vec::with_capacity(n);
    for payload in payloads {
        let body = delivery_body(event, payload.clone());
        for &webhook_id in &webhook_ids {
            let delivery_id = Uuid::new_v4();
            delivery_ids.push(delivery_id);
            wh_ids.push(webhook_id);
            job_payloads.push(json!({
                "webhook_id": webhook_id,
                "delivery_id": delivery_id,
                "event": event,
                "body": body,
            }));
        }
    }

    sqlx::query(
        r#"
        INSERT INTO webhook_deliveries (id, webhook_id, event)
        SELECT x.id, x.wh, $3 FROM unnest($1::uuid[], $2::uuid[]) AS x(id, wh)
        "#,
    )
    .bind(&delivery_ids)
    .bind(&wh_ids)
    .bind(event)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO job_queue (kind, payload)
        SELECT $1, x FROM unnest($2::jsonb[]) AS t(x)
        "#,
    )
    .bind(crate::jobs::KIND_WEBHOOK_DELIVERY)
    .bind(&job_payloads)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(n)
}

pub async fn ping_webhook(state: &AppState, webhook_id: Uuid) -> AppResult<Value> {
    let row: Option<(String, bool)> =
        sqlx::query_as(r#"SELECT url, is_active FROM webhooks WHERE id = $1"#)
            .bind(webhook_id)
            .fetch_optional(&state.db)
            .await?;
    let Some((url, is_active)) = row else {
        return Err(AppError::NotFound);
    };
    if !is_active {
        return Err(AppError::BadRequest("webhook is inactive".into()));
    }
    validate_webhook_url(&url)?;

    let event = "webhook.ping";
    let body = delivery_body(event, json!({ "webhook_id": webhook_id }));
    let mut tx = state.db.begin().await?;
    let delivery_id = enqueue_one(&mut tx, webhook_id, event, &body).await?;
    tx.commit().await?;
    Ok(json!({ "ok": true, "event": event, "delivery_id": delivery_id }))
}

async fn record_delivery(
    pool: &sqlx::PgPool,
    delivery_id: Uuid,
    status: &str,
    attempts: i32,
    last_error: &str,
    response_code: Option<i32>,
) -> Result<(), JobError> {
    sqlx::query(
        r#"
        UPDATE webhook_deliveries
        SET status = $2, attempts = $3, last_error = $4, response_code = $5, updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(delivery_id)
    .bind(status)
    .bind(attempts)
    .bind(last_error)
    .bind(response_code)
    .execute(pool)
    .await
    .map_err(|e| JobError::retry(format!("update delivery: {e}")))?;
    Ok(())
}

async fn attempt_delivery(
    ctx: &JobContext,
    payload: &DeliveryPayload,
) -> (Result<(), JobError>, Option<i32>) {
    let row: Option<(String, String, String)> =
        match sqlx::query_as(r#"SELECT url, secret, format FROM webhooks WHERE id = $1"#)
            .bind(payload.webhook_id)
            .fetch_optional(&ctx.pool)
            .await
        {
            Ok(row) => row,
            Err(e) => return (Err(JobError::retry(format!("load webhook: {e}"))), None),
        };

    let Some((url_raw, secret, format)) = row else {
        return (Err(JobError::permanent("webhook no longer exists")), None);
    };

    let url = match validate_webhook_url(&url_raw) {
        Ok(url) => url,
        Err(e) => return (Err(JobError::permanent(e.to_string())), None),
    };
    let http = match pinned_delivery_client(&url).await {
        Ok(client) => client,
        Err(e) => return (Err(e), None),
    };

    let body_bytes = match format_delivery_bytes(&format, &payload.event, &payload.body) {
        Ok(bytes) => bytes,
        Err(e) => {
            return (
                Err(JobError::permanent(format!("serialize body: {e}"))),
                None,
            )
        }
    };

    let mut req = http
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Suitrun-Event", &payload.event)
        .body(body_bytes.clone());
    // HMAC only on the signed JSON envelope path; Slack/Discord ignore unknown headers
    // but we leave their bodies unsigned so the json path stays the sole signed format.
    if format == "json" {
        req = req.header("X-Suitrun-Signature", sign_payload(&secret, &body_bytes));
    }

    match req.send().await {
        Ok(resp) => {
            let code = i32::from(resp.status().as_u16());
            (classify_delivery_status(resp.status()), Some(code))
        }
        Err(e) => (Err(JobError::retry(e.to_string())), None),
    }
}

/// Emit `run.triaged` once after clustering finishes for a run.
pub async fn enqueue_run_triaged(
    pool: &sqlx::PgPool,
    public_url: Option<&str>,
    run_id: Uuid,
) -> AppResult<usize> {
    #[derive(sqlx::FromRow)]
    struct RunRow {
        project_id: Uuid,
        name: String,
    }
    let Some(run) = sqlx::query_as::<_, RunRow>("SELECT project_id, name FROM runs WHERE id = $1")
        .bind(run_id)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(0);
    };

    let status_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT latest_status, COUNT(*)::bigint
        FROM tests
        WHERE run_id = $1
        GROUP BY latest_status
        "#,
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?;
    let by_status: serde_json::Map<String, Value> = status_rows
        .into_iter()
        .map(|(k, v)| (k, json!(v)))
        .collect();

    let cluster_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM result_clusters WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(pool)
            .await?;

    let new_signature_count: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM result_clusters c
        JOIN runs r ON r.id = c.run_id
        WHERE c.run_id = $1
          AND NOT EXISTS (
            SELECT 1 FROM result_clusters p
            JOIN runs pr ON pr.id = p.run_id
            WHERE p.project_id = c.project_id
              AND p.signature = c.signature
              AND (pr.created_at, pr.id) < (r.created_at, r.id)
          )
        "#,
    )
    .bind(run_id)
    .fetch_one(pool)
    .await?;

    let run_url = public_url
        .filter(|u| !u.is_empty())
        .map(|base| format!("{base}/runs/{run_id}/triage"));

    enqueue_event(
        pool,
        run.project_id,
        "run.triaged",
        json!({
            "run_id": run_id,
            "run_name": run.name,
            "by_status": by_status,
            "cluster_count": cluster_count,
            "new_signature_count": new_signature_count,
            "run_url": run_url,
        }),
    )
    .await
}

/// Job handler for `webhook_delivery`. Queue owns retry/backoff; this writes the audit row.
pub async fn deliver_job(ctx: JobContext) -> Result<(), JobError> {
    let payload: DeliveryPayload = serde_json::from_value(ctx.payload.clone())
        .map_err(|e| JobError::permanent(format!("webhook payload: {e}")))?;

    let (result, response_code) = attempt_delivery(&ctx, &payload).await;
    let transition = job_transition(&result, ctx.attempts);
    let status = match transition.status {
        "done" => "delivered",
        other => other,
    };
    record_delivery(
        &ctx.pool,
        payload.delivery_id,
        status,
        ctx.attempts,
        transition.error.as_deref().unwrap_or(""),
        response_code,
    )
    .await?;
    result
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use axum::response::Redirect;
    use axum::routing::{get, post};
    use axum::Router;

    use super::*;

    #[test]
    fn signature_is_stable() {
        let a = sign_payload("secret", b"{\"a\":1}");
        let b = sign_payload("secret", b"{\"a\":1}");
        assert_eq!(a, b);
        assert!(a.starts_with("sha256="));
    }

    #[test]
    fn blocks_ssrf_special_ranges() {
        let cases = [
            // mapped / compatible
            ("::ffff:127.0.0.1", true),
            ("::ffff:10.0.0.1", true),
            ("::ffff:169.254.169.254", true),
            ("::127.0.0.1", true),
            // NAT64 64:ff9b::/96
            ("64:ff9b::7f00:1", true),
            ("64:ff9b::a00:1", true),
            // NAT64 64:ff9b:1::/48 (RFC 6052 layout)
            ("64:ff9b:1:7f00:0:100::", true),
            ("64:ff9b:1:a9fe:a9:fe00::", true),
            // 6to4 2002::/16
            ("2002:7f00:1::", true),
            ("2002:0a00:0001::", true),
            // SIIT ::ffff:0:0:0/96
            ("::ffff:0:7f00:1", true),
            // site-local + multicast
            ("fec0::1", true),
            ("ff02::1", true),
            // extra IPv4 ranges
            ("100.64.0.1", true),
            ("192.0.0.1", true),
            ("198.18.0.1", true),
            ("224.0.0.1", true),
            ("240.0.0.1", true),
            // public
            ("8.8.8.8", false),
            ("2001:4860:4860::8888", false),
        ];
        for (raw, blocked) in cases {
            let ip: IpAddr = raw.parse().unwrap();
            assert_eq!(is_blocked_ip(ip), blocked, "{raw}");
        }
    }

    #[test]
    fn validate_resolved_rejects_private_and_mixed() {
        let _deny = DenyPrivateWebhooks::enter();
        let private: SocketAddr = "127.0.0.1:443".parse().unwrap();
        let public: SocketAddr = "8.8.8.8:443".parse().unwrap();
        assert!(validate_resolved(&[private]).is_err());
        assert!(validate_resolved(&[public, private]).is_err());
        assert!(validate_resolved(&[public]).is_ok());
        assert!(validate_resolved(&[]).is_err());
    }

    #[test]
    fn validates_urls() {
        let _deny = DenyPrivateWebhooks::enter();
        for raw in [
            "http://127.0.0.1/hook",
            "http://localhost/hook",
            "http://10.0.0.5/hook",
            "http://192.168.1.1/hook",
            "http://169.254.169.254/latest",
            "http://[::1]/hook",
            "http://[::ffff:127.0.0.1]/hook",
            "http://[::ffff:169.254.169.254]/latest",
            "http://[64:ff9b::7f00:1]/hook",
            "ftp://example.com/hook",
            "not-a-url",
        ] {
            assert!(validate_webhook_url(raw).is_err(), "{raw}");
        }
        assert_eq!(
            validate_webhook_url("https://hooks.example.com/suitrun")
                .unwrap()
                .host_str(),
            Some("hooks.example.com")
        );
    }

    #[tokio::test]
    async fn delivery_builder_does_not_follow_redirect_to_loopback() {
        let hit = Arc::new(AtomicBool::new(false));
        let hit_priv = hit.clone();
        let private = Router::new().route(
            "/secret",
            get(move || {
                let hit = hit_priv.clone();
                async move {
                    hit.store(true, Ordering::SeqCst);
                    "private"
                }
            }),
        );
        let priv_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let priv_addr = priv_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(priv_listener, private).await.unwrap() });

        let target = format!("http://{priv_addr}/secret");
        let public = Router::new().route(
            "/hook",
            post(move || {
                let target = target.clone();
                async move { Redirect::temporary(&target) }
            }),
        );
        let pub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pub_addr = pub_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(pub_listener, public).await.unwrap() });

        let client = delivery_http_builder().build().unwrap();
        let resp = client
            .post(format!("http://{pub_addr}/hook"))
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_redirection(), "{}", resp.status());
        assert!(!hit.load(Ordering::SeqCst));
    }

    #[test]
    fn pin_addrs_succeeds_with_public_stub() {
        let addr: SocketAddr = "8.8.8.8:443".parse().unwrap();
        let builder = pin_addrs(delivery_http_builder(), "hooks.test", &[addr]).unwrap();
        assert!(builder.build().is_ok());
    }

    #[test]
    fn redirect_status_is_permanent_job_error() {
        let err = classify_delivery_status(reqwest::StatusCode::TEMPORARY_REDIRECT).unwrap_err();
        assert!(matches!(err, JobError::Permanent(_)), "{err:?}");
        assert!(classify_delivery_status(reqwest::StatusCode::OK).is_ok());
        let retry = classify_delivery_status(reqwest::StatusCode::BAD_GATEWAY).unwrap_err();
        assert!(matches!(retry, JobError::Retryable(_)), "{retry:?}");
    }

    #[tokio::test]
    async fn pin_rejects_host_that_resolves_private() {
        let _deny = DenyPrivateWebhooks::enter();
        let url = url::Url::parse("http://localhost/hook").unwrap();
        let err = pinned_delivery_client(&url).await.unwrap_err();
        let msg = match &err {
            JobError::Permanent(m) | JobError::Retryable(m) => m.as_str(),
        };
        assert!(
            msg.contains("private") || msg.contains("loopback"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn pinned_client_connects_to_resolved_addrs() {
        let app = Router::new().route("/ok", get(|| async { "ok" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = delivery_http_builder()
            .resolve_to_addrs("hooks.test", &[addr])
            .build()
            .unwrap();
        let resp = client
            .get("http://hooks.test/ok")
            .send()
            .await
            .expect("connect via pinned resolve");
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.text().await.unwrap(), "ok");
    }

    #[test]
    fn format_by_status_is_deterministic() {
        assert_eq!(
            format_by_status(&json!({"failed": 2, "passed": 10, "blocked": 0})),
            "2 failed, 10 passed"
        );
        assert_eq!(format_by_status(&json!({})), "");
    }

    #[test]
    fn slack_escapes_channel_ping_and_caps_length() {
        let text = escape_slack_text("hi <!channel> & <!here>");
        assert_eq!(text, "hi &lt;!channel&gt; &amp; &lt;!here&gt;");

        // Place `&` so escape expands to `&amp;` and the 3000-char cut lands mid-entity.
        let head = "Suitrun triage finished for ";
        let tail = ": 1 clusters, 0 new signatures. Statuses: 1 failed. — http://suitrun.test/r";
        let amp_at = 2996usize; // take(2999) includes `&am` of `&amp;`
        let n = amp_at - head.len();
        let name = format!("{}&", "x".repeat(n));
        let envelope = json!({
            "event": "run.triaged",
            "payload": {
                "run_name": name,
                "cluster_count": 1,
                "new_signature_count": 0,
                "by_status": {"failed": 1},
                "run_url": "http://suitrun.test/r"
            }
        });
        let raw = chat_notification_text("run.triaged", &envelope);
        assert_eq!(raw, format!("{head}{}&{tail}", "x".repeat(n)));
        let escaped = escape_slack_text(&raw);
        assert!(escaped.chars().count() > 3000);
        let expected = format!("{}{}…", head, "x".repeat(n));
        assert_eq!(truncate_slack_escaped(&escaped, 3000), expected);

        let slack: Value = serde_json::from_slice(
            &format_delivery_bytes("slack", "run.triaged", &envelope).unwrap(),
        )
        .unwrap();
        let t = slack["text"].as_str().unwrap();
        assert_eq!(t, expected);
        assert_eq!(t.chars().count(), amp_at + 1);
        assert!(t.chars().count() <= 3000);
        assert!(t.ends_with('…'));
        assert!(!t.contains('&'));

        let ping = json!({
            "event": "run.triaged",
            "payload": {
                "run_name": "<!channel> boom",
                "cluster_count": 1,
                "new_signature_count": 0,
                "by_status": {"failed": 1},
                "run_url": "http://suitrun.test/r"
            }
        });
        let slack_ping: Value =
            serde_json::from_slice(&format_delivery_bytes("slack", "run.triaged", &ping).unwrap())
                .unwrap();
        let tp = slack_ping["text"].as_str().unwrap();
        assert!(!tp.contains("<!channel>"));
        assert!(tp.contains("&lt;!channel&gt;"));

        let discord: Value = serde_json::from_slice(
            &format_delivery_bytes("discord", "run.triaged", &envelope).unwrap(),
        )
        .unwrap();
        let c = discord["content"].as_str().unwrap();
        assert!(c.chars().count() <= DISCORD_CONTENT_MAX);
        assert_eq!(discord["allowed_mentions"]["parse"], json!([]));
    }

    #[test]
    fn ssrf_rejects_loopback_without_test_override() {
        let _deny = DenyPrivateWebhooks::enter();
        assert!(validate_webhook_url("http://127.0.0.1/hook").is_err());
    }

    async fn seed_webhook(pool: &sqlx::PgPool, url: &str, events: &[&str]) -> Uuid {
        seed_webhook_format(pool, url, events, "json").await
    }

    async fn seed_webhook_format(
        pool: &sqlx::PgPool,
        url: &str,
        events: &[&str],
        format: &str,
    ) -> Uuid {
        let key = format!("wh{}", &Uuid::new_v4().simple().to_string()[..8]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'hooks') RETURNING id",
        )
        .bind(&key)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, format, is_active)
            VALUES ($1, $2, 's3cret', $3, $4, TRUE)
            "#,
        )
        .bind(project_id)
        .bind(url)
        .bind(events)
        .bind(format)
        .execute(pool)
        .await
        .unwrap();
        project_id
    }

    db_test!(enqueue_persists_delivery_job, |pool, _dir| {
        let project_id =
            seed_webhook(&pool, "https://hooks.example.com/a", &["result.created"]).await;
        assert_eq!(
            enqueue_event(&pool, project_id, "result.created", json!({}))
                .await
                .unwrap(),
            1
        );
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind = 'webhook_delivery' AND status = 'pending'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
    });

    db_test!(delivery_rejects_private_url, |pool, dir| {
        let _deny = DenyPrivateWebhooks::enter();
        let project_id = seed_webhook(&pool, "http://127.0.0.1/hook", &["*"]).await;
        enqueue_event(&pool, project_id, "webhook.ping", json!({}))
            .await
            .unwrap();
        let http = crate::state::http_client();
        let clients = jobs::WorkerClients::for_tests(http, dir.clone());
        assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 1);

        let (job_status, attempts): (String, i32) = sqlx::query_as(
            "SELECT status, attempts FROM job_queue WHERE kind = 'webhook_delivery'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((job_status.as_str(), attempts), ("failed", 1));

        let del_status: String =
            sqlx::query_scalar("SELECT status FROM webhook_deliveries LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(del_status, "failed");
        assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 0);
    });

    db_test!(
        slack_and_discord_delivery_bodies_via_deliver_job,
        |pool, dir| {
            use std::sync::Mutex;
            let seen = Arc::new(Mutex::new(Vec::<(String, bool, Vec<u8>)>::new()));
            let seen_c = seen.clone();
            let app = Router::new().route(
                "/hook",
                post(move |req: axum::http::Request<axum::body::Body>| {
                    let seen = seen_c.clone();
                    async move {
                        let has_sig = req.headers().contains_key("x-suitrun-signature");
                        let sig = req
                            .headers()
                            .get("x-suitrun-signature")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        let bytes = axum::body::to_bytes(req.into_body(), 64 * 1024)
                            .await
                            .unwrap()
                            .to_vec();
                        seen.lock().unwrap().push((sig, has_sig, bytes));
                        axum::http::StatusCode::OK
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let hook_url = format!("http://{addr}/hook");
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            {
                let _deny = DenyPrivateWebhooks::enter();
                assert!(validate_webhook_url(&hook_url).is_err());
            }
            let _allow = AllowPrivateWebhooks::enter();

            let payload = json!({
                "run_name": "ci",
                "cluster_count": 3,
                "new_signature_count": 1,
                "by_status": {"failed": 3},
                "run_url": "http://suitrun.test/r"
            });
            let http = crate::state::http_client();
            let clients = jobs::WorkerClients::for_tests(http, dir.clone());

            for (format, expect_sig) in [("slack", false), ("discord", false), ("json", true)] {
                sqlx::query("DELETE FROM job_queue")
                    .execute(&pool)
                    .await
                    .unwrap();
                sqlx::query("DELETE FROM webhook_deliveries")
                    .execute(&pool)
                    .await
                    .unwrap();
                sqlx::query("DELETE FROM webhooks")
                    .execute(&pool)
                    .await
                    .unwrap();

                let project_id =
                    seed_webhook_format(&pool, &hook_url, &["run.triaged"], format).await;
                assert_eq!(
                    enqueue_event(&pool, project_id, "run.triaged", payload.clone())
                        .await
                        .unwrap(),
                    1
                );
                assert_eq!(jobs::run_once_for_tests(&pool, &clients).await, 1);

                let (sig, has_sig, raw) = seen.lock().unwrap().pop().expect(format);
                assert_eq!(has_sig, expect_sig, "{format}");
                let body: Value = serde_json::from_slice(&raw).unwrap();
                match format {
                    "slack" => {
                        let text = body["text"].as_str().unwrap();
                        assert!(text.contains("3 clusters"));
                        assert!(text.contains("3 failed"));
                        assert!(body.get("event").is_none());
                    }
                    "discord" => {
                        assert!(body["content"].as_str().unwrap().contains("3 clusters"));
                        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
                    }
                    "json" => {
                        assert_eq!(body["event"], "run.triaged");
                        assert_eq!(sig, sign_payload("s3cret", &raw));
                    }
                    _ => unreachable!(),
                }
                let del_status: String =
                    sqlx::query_scalar("SELECT status FROM webhook_deliveries LIMIT 1")
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                assert_eq!(del_status, "delivered", "{format}");
            }
        }
    );
}
