use std::net::IpAddr;

use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use url::Host;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    jobs::{self, JobContext, JobError, MAX_ATTEMPTS},
    state::AppState,
};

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

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_unspecified()
        }
    }
}

fn reject_blocked_host(url: &url::Url) -> Result<(), String> {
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

/// DNS-resolve domain hosts and reject private answers (literal IPs already checked).
async fn assert_dns_safe(url: &url::Url) -> Result<(), JobError> {
    let Some(Host::Domain(host)) = url.host() else {
        return Ok(());
    };
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| JobError::retry(format!("dns lookup failed: {e}")))?;
    for addr in addrs {
        if is_blocked_ip(addr.ip()) {
            return Err(JobError::permanent(format!(
                "webhook host resolves to a private or loopback address ({})",
                addr.ip()
            )));
        }
    }
    Ok(())
}

fn delivery_body(event: &str, payload: Value) -> Value {
    json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": payload,
    })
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

    let body = delivery_body(event, payload);
    for webhook_id in &webhook_ids {
        enqueue_one(&mut tx, *webhook_id, event, &body).await?;
    }
    let n = webhook_ids.len();
    tx.commit().await?;
    Ok(n)
}

/// Best-effort enqueue from API request paths (result/run updates).
pub async fn enqueue_event_best_effort(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payload: Value,
) {
    if let Err(e) = enqueue_event(pool, project_id, event, payload).await {
        tracing::warn!(error = %e, %event, %project_id, "failed to enqueue webhook deliveries");
    }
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

fn audit_status(result: &Result<(), JobError>, attempts: i32) -> &'static str {
    match result {
        Ok(()) => "delivered",
        Err(JobError::Permanent(_)) => "failed",
        Err(JobError::Retryable(_)) if attempts >= MAX_ATTEMPTS => "failed",
        Err(JobError::Retryable(_)) => "pending",
    }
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
    let row: Option<(String, String)> =
        match sqlx::query_as(r#"SELECT url, secret FROM webhooks WHERE id = $1"#)
            .bind(payload.webhook_id)
            .fetch_optional(&ctx.pool)
            .await
        {
            Ok(row) => row,
            Err(e) => return (Err(JobError::retry(format!("load webhook: {e}"))), None),
        };

    let Some((url_raw, secret)) = row else {
        return (Err(JobError::permanent("webhook no longer exists")), None);
    };

    let url = match validate_webhook_url(&url_raw) {
        Ok(url) => url,
        Err(e) => return (Err(JobError::permanent(e.to_string())), None),
    };
    if let Err(e) = assert_dns_safe(&url).await {
        return (Err(e), None);
    }

    let body_bytes = match serde_json::to_vec(&payload.body) {
        Ok(bytes) => bytes,
        Err(e) => return (Err(JobError::permanent(format!("serialize body: {e}"))), None),
    };
    let signature = sign_payload(&secret, &body_bytes);

    match ctx
        .http
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Suitrun-Signature", &signature)
        .header("X-Suitrun-Event", &payload.event)
        .body(body_bytes)
        .send()
        .await
    {
        Ok(resp) => {
            let code = i32::from(resp.status().as_u16());
            if resp.status().is_success() {
                (Ok(()), Some(code))
            } else {
                (Err(JobError::retry(format!("HTTP {code}"))), Some(code))
            }
        }
        Err(e) => (Err(JobError::retry(e.to_string())), None),
    }
}

/// Job handler for `webhook_delivery`. Queue owns retry/backoff; this writes the audit row.
pub async fn deliver_job(ctx: JobContext) -> Result<(), JobError> {
    let payload: DeliveryPayload = serde_json::from_value(ctx.payload.clone())
        .map_err(|e| JobError::permanent(format!("webhook payload: {e}")))?;

    let (result, response_code) = attempt_delivery(&ctx, &payload).await;
    let status = audit_status(&result, ctx.attempts);
    let last_error = match &result {
        Ok(()) => "",
        Err(e) => e.message(),
    };
    record_delivery(
        &ctx.pool,
        payload.delivery_id,
        status,
        ctx.attempts,
        last_error,
        response_code,
    )
    .await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_is_stable() {
        let a = sign_payload("secret", b"{\"a\":1}");
        let b = sign_payload("secret", b"{\"a\":1}");
        assert_eq!(a, b);
        assert!(a.starts_with("sha256="));
    }

    #[test]
    fn validates_urls() {
        for raw in [
            "http://127.0.0.1/hook",
            "http://localhost/hook",
            "http://10.0.0.5/hook",
            "http://192.168.1.1/hook",
            "http://169.254.169.254/latest",
            "http://[::1]/hook",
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

    #[test]
    fn audit_status_marks_terminal_retry_failed() {
        assert_eq!(audit_status(&Ok(()), 1), "delivered");
        assert_eq!(
            audit_status(&Err(JobError::permanent("bad")), 1),
            "failed"
        );
        assert_eq!(
            audit_status(&Err(JobError::retry("http")), 1),
            "pending"
        );
        assert_eq!(
            audit_status(&Err(JobError::retry("http")), MAX_ATTEMPTS),
            "failed"
        );
    }

    async fn seed_webhook(pool: &sqlx::PgPool, url: &str, events: &[&str]) -> Uuid {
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
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, $2, 's', $3, TRUE)
            "#,
        )
        .bind(project_id)
        .bind(url)
        .bind(events)
        .execute(pool)
        .await
        .unwrap();
        project_id
    }

    db_test!(enqueue_persists_delivery_job, |pool, _dir| {
        let project_id =
            seed_webhook(&pool, "https://hooks.example.com/a", &["result.created"]).await;
        assert_eq!(
            enqueue_event(&pool, project_id, "result.created", json!({})).await.unwrap(),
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

    db_test!(delivery_rejects_private_url, |pool, _dir| {
        let project_id = seed_webhook(&pool, "http://127.0.0.1/hook", &["*"]).await;
        enqueue_event(&pool, project_id, "webhook.ping", json!({}))
            .await
            .unwrap();
        let http = crate::state::http_client();
        assert_eq!(jobs::run_once(&pool, &http, 10).await.unwrap(), 1);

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
        assert_eq!(jobs::run_once(&pool, &http, 10).await.unwrap(), 0);
    });
}
