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
    jobs::{self, JobContext, JobError},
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
    match url.host() {
        None => Err("webhook url requires a host".into()),
        Some(Host::Domain(host)) if host.eq_ignore_ascii_case("localhost") => {
            Err("webhook url must not target localhost".into())
        }
        Some(Host::Ipv4(ip)) if is_blocked_ip(IpAddr::V4(ip)) => {
            Err("webhook url must not target a private or loopback address".into())
        }
        Some(Host::Ipv6(ip)) if is_blocked_ip(IpAddr::V6(ip)) => {
            Err("webhook url must not target a private or loopback address".into())
        }
        Some(Host::Domain(_) | Host::Ipv4(_) | Host::Ipv6(_)) => Ok(()),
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

async fn insert_delivery_job(
    pool: &sqlx::PgPool,
    webhook_id: Uuid,
    event: &str,
    payload: Value,
) -> AppResult<Uuid> {
    let body = json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": payload,
    });
    let delivery_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO webhook_deliveries (webhook_id, event, status, attempts)
        VALUES ($1, $2, 'pending', 0)
        RETURNING id
        "#,
    )
    .bind(webhook_id)
    .bind(event)
    .fetch_one(pool)
    .await?;
    jobs::enqueue_webhook_delivery(pool, webhook_id, delivery_id, event, &body).await?;
    Ok(delivery_id)
}

/// Enqueue one durable delivery job per matching active webhook.
pub async fn enqueue_event(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    event: &str,
    payload: Value,
) -> AppResult<usize> {
    let rows: Vec<(Uuid, Vec<String>)> = sqlx::query_as(
        r#"
        SELECT id, events
        FROM webhooks
        WHERE project_id = $1 AND is_active = TRUE
        "#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;

    let mut enqueued = 0;
    for (webhook_id, events) in rows {
        if !events.is_empty() && !events.iter().any(|e| e == event || e == "*") {
            continue;
        }
        insert_delivery_job(pool, webhook_id, event, payload.clone()).await?;
        enqueued += 1;
    }
    Ok(enqueued)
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
    let delivery_id = insert_delivery_job(
        &state.db,
        webhook_id,
        "webhook.ping",
        json!({ "webhook_id": webhook_id }),
    )
    .await?;
    Ok(json!({ "ok": true, "event": "webhook.ping", "delivery_id": delivery_id }))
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

/// Job handler for `webhook_delivery`. Queue owns retry/backoff; this writes the audit row.
pub async fn deliver_job(ctx: JobContext) -> Result<(), JobError> {
    let DeliveryPayload {
        webhook_id,
        delivery_id,
        event,
        body,
    } = serde_json::from_value(ctx.payload.clone())
        .map_err(|e| JobError::permanent(format!("webhook payload: {e}")))?;

    let row: Option<(String, String)> =
        sqlx::query_as(r#"SELECT url, secret FROM webhooks WHERE id = $1"#)
            .bind(webhook_id)
            .fetch_optional(&ctx.pool)
            .await
            .map_err(|e| JobError::retry(format!("load webhook: {e}")))?;

    let Some((url_raw, secret)) = row else {
        record_delivery(
            &ctx.pool,
            delivery_id,
            "failed",
            ctx.attempts,
            "webhook no longer exists",
            None,
        )
        .await?;
        return Err(JobError::permanent("webhook no longer exists"));
    };

    let url = match validate_webhook_url(&url_raw) {
        Ok(url) => url,
        Err(e) => {
            let msg = e.to_string();
            record_delivery(&ctx.pool, delivery_id, "failed", ctx.attempts, &msg, None).await?;
            return Err(JobError::permanent(msg));
        }
    };
    if let Err(e) = assert_dns_safe(&url).await {
        let failed = matches!(e, JobError::Permanent(_));
        record_delivery(
            &ctx.pool,
            delivery_id,
            if failed { "failed" } else { "pending" },
            ctx.attempts,
            e.message(),
            None,
        )
        .await?;
        return Err(e);
    }

    let body_bytes = serde_json::to_vec(&body)
        .map_err(|e| JobError::permanent(format!("serialize body: {e}")))?;
    let signature = sign_payload(&secret, &body_bytes);

    let result = ctx
        .http
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Suitrun-Signature", &signature)
        .header("X-Suitrun-Event", &event)
        .body(body_bytes)
        .send()
        .await;

    match result {
        Ok(resp) if resp.status().is_success() => {
            let code = i32::from(resp.status().as_u16());
            record_delivery(&ctx.pool, delivery_id, "delivered", ctx.attempts, "", Some(code))
                .await?;
            Ok(())
        }
        Ok(resp) => {
            let code = i32::from(resp.status().as_u16());
            let err = format!("HTTP {code}");
            // Leave status pending; the queue owns retry vs terminal.
            record_delivery(
                &ctx.pool,
                delivery_id,
                "pending",
                ctx.attempts,
                &err,
                Some(code),
            )
            .await?;
            Err(JobError::retry(err))
        }
        Err(e) => {
            let err = e.to_string();
            record_delivery(&ctx.pool, delivery_id, "pending", ctx.attempts, &err, None).await?;
            Err(JobError::retry(err))
        }
    }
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

    db_test!(enqueue_persists_delivery_job, |pool, _dir| {
        let key = format!("wh{}", &Uuid::new_v4().simple().to_string()[..8]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'hooks') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, 'https://hooks.example.com/a', 's', ARRAY['result.created'], TRUE)
            "#,
        )
        .bind(project_id)
        .execute(&pool)
        .await
        .unwrap();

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
        let key = format!("pr{}", &Uuid::new_v4().simple().to_string()[..8]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'private') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, 'http://127.0.0.1/hook', 's', ARRAY['*'], TRUE)
            "#,
        )
        .bind(project_id)
        .execute(&pool)
        .await
        .unwrap();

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
