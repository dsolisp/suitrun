use std::net::IpAddr;

use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    jobs::{self, JobContext, JobError, MAX_ATTEMPTS},
    state::AppState,
};

type HmacSha256 = Hmac<Sha256>;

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

/// `Url::host_str()` keeps brackets around IPv6 literals (`[::1]`).
fn host_literal_ip(host: &str) -> Option<IpAddr> {
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    host.parse().ok()
}

/// Reject non-http(s) URLs and literal loopback/private destinations.
pub fn validate_webhook_url(raw: &str) -> AppResult<reqwest::Url> {
    let url = reqwest::Url::parse(raw)
        .map_err(|e| AppError::BadRequest(format!("invalid webhook url: {e}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(AppError::BadRequest(
            "webhook url must use http or https".into(),
        ));
    }
    let Some(host) = url.host_str() else {
        return Err(AppError::BadRequest("webhook url requires a host".into()));
    };
    if host.eq_ignore_ascii_case("localhost") {
        return Err(AppError::BadRequest(
            "webhook url must not target localhost".into(),
        ));
    }
    if let Some(ip) = host_literal_ip(host) {
        if is_blocked_ip(ip) {
            return Err(AppError::BadRequest(
                "webhook url must not target a private or loopback address".into(),
            ));
        }
    }
    Ok(url)
}

async fn assert_destination_safe(url: &reqwest::Url) -> Result<(), JobError> {
    let host = url
        .host_str()
        .ok_or_else(|| JobError::permanent("webhook url requires a host"))?;
    if host.eq_ignore_ascii_case("localhost") {
        return Err(JobError::permanent("webhook url targets localhost"));
    }
    if let Some(ip) = host_literal_ip(host) {
        if is_blocked_ip(ip) {
            return Err(JobError::permanent(
                "webhook url targets a private or loopback address",
            ));
        }
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let lookup_host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let addrs = tokio::net::lookup_host((lookup_host, port))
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

    let body = json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": payload,
    });

    let mut enqueued = 0;
    for (webhook_id, events) in rows {
        if !events.is_empty() && !events.iter().any(|e| e == event || e == "*") {
            continue;
        }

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

    let event = "webhook.ping";
    let body = json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": { "webhook_id": webhook_id },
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
    .fetch_one(&state.db)
    .await?;
    jobs::enqueue_webhook_delivery(&state.db, webhook_id, delivery_id, event, &body).await?;
    Ok(json!({ "ok": true, "event": event, "delivery_id": delivery_id }))
}

async fn update_delivery(
    pool: &sqlx::PgPool,
    delivery_id: Uuid,
    status: &str,
    attempts: i32,
    last_error: &str,
    response_code: Option<i32>,
) -> Result<(), sqlx::Error> {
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
    .await?;
    Ok(())
}

/// Job handler for `webhook_delivery`.
pub async fn deliver_job(ctx: JobContext) -> Result<(), JobError> {
    let delivery_id = payload_uuid(&ctx.payload, "delivery_id")?;
    let webhook_id = payload_uuid(&ctx.payload, "webhook_id")?;
    let event = ctx
        .payload
        .get("event")
        .and_then(Value::as_str)
        .ok_or_else(|| JobError::permanent("webhook payload requires string event"))?
        .to_string();
    let body = ctx
        .payload
        .get("body")
        .cloned()
        .ok_or_else(|| JobError::permanent("webhook payload requires body"))?;

    let row: Option<(String, String)> = sqlx::query_as(
        r#"SELECT url, secret FROM webhooks WHERE id = $1"#,
    )
    .bind(webhook_id)
    .fetch_optional(&ctx.pool)
    .await
    .map_err(|e| JobError::retry(format!("load webhook: {e}")))?;

    let Some((url_raw, secret)) = row else {
        let _ = update_delivery(
            &ctx.pool,
            delivery_id,
            "failed",
            ctx.attempts,
            "webhook no longer exists",
            None,
        )
        .await;
        return Err(JobError::permanent("webhook no longer exists"));
    };

    let url = match validate_webhook_url(&url_raw) {
        Ok(url) => url,
        Err(e) => {
            let msg = e.to_string();
            let _ = update_delivery(&ctx.pool, delivery_id, "failed", ctx.attempts, &msg, None)
                .await;
            return Err(JobError::permanent(msg));
        }
    };

    if let Err(e) = assert_destination_safe(&url).await {
        let msg = e.message().to_string();
        let permanent = matches!(e, JobError::Permanent(_));
        let _ = update_delivery(
            &ctx.pool,
            delivery_id,
            if permanent { "failed" } else { "pending" },
            ctx.attempts,
            &msg,
            None,
        )
        .await;
        return Err(e);
    }

    let body_bytes = serde_json::to_vec(&body)
        .map_err(|e| JobError::permanent(format!("serialize body: {e}")))?;
    let signature = sign_payload(&secret, &body_bytes);

    match ctx
        .http
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Suitrun-Signature", &signature)
        .header("X-Suitrun-Event", &event)
        .body(body_bytes)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let code = i32::from(resp.status().as_u16());
            update_delivery(&ctx.pool, delivery_id, "delivered", ctx.attempts, "", Some(code))
                .await
                .map_err(|e| JobError::retry(format!("update delivery: {e}")))?;
            Ok(())
        }
        Ok(resp) => {
            let code = i32::from(resp.status().as_u16());
            retry_delivery(&ctx.pool, delivery_id, ctx.attempts, format!("HTTP {code}"), Some(code))
                .await
        }
        Err(e) => retry_delivery(&ctx.pool, delivery_id, ctx.attempts, e.to_string(), None).await,
    }
}

async fn retry_delivery(
    pool: &sqlx::PgPool,
    delivery_id: Uuid,
    attempts: i32,
    err: String,
    response_code: Option<i32>,
) -> Result<(), JobError> {
    let status = if attempts >= MAX_ATTEMPTS {
        "failed"
    } else {
        "pending"
    };
    update_delivery(pool, delivery_id, status, attempts, &err, response_code)
        .await
        .map_err(|e| JobError::retry(format!("update delivery: {e}")))?;
    Err(JobError::retry(err))
}

fn payload_uuid(payload: &Value, key: &str) -> Result<Uuid, JobError> {
    let Some(raw) = payload.get(key).and_then(Value::as_str) else {
        return Err(JobError::permanent(format!(
            "webhook payload requires string {key}"
        )));
    };
    Uuid::parse_str(raw)
        .map_err(|_| JobError::permanent(format!("webhook payload {key} is not a uuid: {raw}")))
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
    fn rejects_private_and_loopback_urls() {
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
            assert!(
                validate_webhook_url(raw).is_err(),
                "expected reject for {raw}"
            );
        }
    }

    #[test]
    fn accepts_public_https_url() {
        let url = validate_webhook_url("https://hooks.example.com/suitrun").unwrap();
        assert_eq!(url.host_str(), Some("hooks.example.com"));
    }

    db_test!(enqueue_event_creates_one_job_per_matching_webhook, |pool, _dir| {
        let key = format!("wh{}", &Uuid::new_v4().simple().to_string()[..8]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'hooks') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();

        let matching: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, 'https://hooks.example.com/a', 's', ARRAY['result.created'], TRUE)
            RETURNING id
            "#,
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let _other: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, 'https://hooks.example.com/b', 's', ARRAY['run.updated'], TRUE)
            RETURNING id
            "#,
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let n = enqueue_event(
            &pool,
            project_id,
            "result.created",
            json!({ "ok": true }),
        )
        .await
        .unwrap();
        assert_eq!(n, 1);

        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM job_queue WHERE kind = 'webhook_delivery'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(jobs, 1);

        let delivery_webhook: Uuid = sqlx::query_scalar(
            "SELECT webhook_id FROM webhook_deliveries WHERE status = 'pending'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(delivery_webhook, matching);
    });

    db_test!(delivery_marks_private_url_failed_without_retry, |pool, _dir| {
        let key = format!("pr{}", &Uuid::new_v4().simple().to_string()[..8]);
        let project_id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, 'private') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Bypass create-time validation to prove delivery-time SSRF guard.
        let webhook_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO webhooks (project_id, url, secret, events, is_active)
            VALUES ($1, 'http://127.0.0.1/hook', 's', ARRAY['*'], TRUE)
            RETURNING id
            "#,
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        enqueue_event(&pool, project_id, "webhook.ping", json!({}))
            .await
            .unwrap();

        let http = crate::state::http_client();
        assert_eq!(jobs::run_once(&pool, &http, 10).await.unwrap(), 1);

        let (job_status, attempts, last_error): (String, i32, Option<String>) =
            sqlx::query_as(
                "SELECT status, attempts, last_error FROM job_queue WHERE kind = 'webhook_delivery'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(job_status, "failed");
        assert_eq!(attempts, 1);
        let last_error = last_error.unwrap();
        assert!(
            last_error.contains("private")
                || last_error.contains("loopback")
                || last_error.contains("localhost"),
            "{last_error}"
        );

        let (del_status, del_err): (String, Option<String>) = sqlx::query_as(
            "SELECT status, last_error FROM webhook_deliveries WHERE webhook_id = $1",
        )
        .bind(webhook_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(del_status, "failed");
        let del_err = del_err.unwrap();
        assert!(
            del_err.contains("private")
                || del_err.contains("loopback")
                || del_err.contains("localhost"),
            "{del_err}"
        );

        assert_eq!(jobs::run_once(&pool, &http, 10).await.unwrap(), 0);
    });
}
