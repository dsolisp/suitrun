use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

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

fn is_blocked_v4(v4: Ipv4Addr) -> bool {
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            // Native IPv6 first: ::1 is also IPv4-compatible (::0.0.0.1) via to_ipv4().
            if v6.is_loopback()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_unspecified()
            {
                return true;
            }
            // ::ffff:a.b.c.d and other embedded IPv4 forms count as their IPv4 address.
            if let Some(v4) = v6.to_ipv4() {
                return is_blocked_v4(v4);
            }
            false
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

/// Resolve once, reject private answers, pin the checked IP so connect cannot rebind.
async fn pinned_delivery_client(url: &url::Url) -> Result<reqwest::Client, JobError> {
    crate::tls::ensure_crypto_provider();
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none());

    if let Some(Host::Domain(host)) = url.host() {
        let port = url.port_or_known_default().unwrap_or(80);
        let addrs: Vec<_> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| JobError::retry(format!("dns lookup failed: {e}")))?
            .collect();
        if addrs.is_empty() {
            return Err(JobError::permanent("webhook host resolved to no addresses"));
        }
        for addr in &addrs {
            if is_blocked_ip(addr.ip()) {
                return Err(JobError::permanent(format!(
                    "webhook host resolves to a private or loopback address ({})",
                    addr.ip()
                )));
            }
        }
        builder = builder.resolve(host, addrs[0]);
    }

    builder
        .build()
        .map_err(|e| JobError::retry(format!("http client: {e}")))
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
    let http = match pinned_delivery_client(&url).await {
        Ok(client) => client,
        Err(e) => return (Err(e), None),
    };

    let body_bytes = match serde_json::to_vec(&payload.body) {
        Ok(bytes) => bytes,
        Err(e) => {
            return (
                Err(JobError::permanent(format!("serialize body: {e}"))),
                None,
            )
        }
    };
    let signature = sign_payload(&secret, &body_bytes);

    match http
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
    fn blocks_mapped_and_embedded_ipv4() {
        for raw in [
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:192.168.0.1",
            "::127.0.0.1",
        ] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_blocked_ip(ip), "{raw}");
        }
        assert!(!is_blocked_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_blocked_ip("2001:4860:4860::8888".parse().unwrap()));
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
            "http://[::ffff:127.0.0.1]/hook",
            "http://[::ffff:169.254.169.254]/latest",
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
    async fn delivery_client_does_not_follow_redirect_to_loopback() {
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

        crate::tls::ensure_crypto_provider();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let resp = client
            .post(format!("http://{pub_addr}/hook"))
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_redirection(), "{}", resp.status());
        assert!(!hit.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn pin_rejects_host_that_resolves_private() {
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
}
