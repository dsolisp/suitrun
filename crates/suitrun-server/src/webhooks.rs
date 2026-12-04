use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    state::AppState,
};

type HmacSha256 = Hmac<Sha256>;

pub fn sign_payload(secret: &str, body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// Best-effort delivery to all active project webhooks matching `event`.
pub fn spawn_deliver_event(state: AppState, project_id: Uuid, event: &str, payload: Value) {
    let event = event.to_string();
    tokio::spawn(async move {
        if let Err(e) = deliver_event(&state, project_id, &event, payload).await {
            tracing::warn!(error = %e, "webhook delivery failed");
        }
    });
}

async fn deliver_event(
    state: &AppState,
    project_id: Uuid,
    event: &str,
    payload: Value,
) -> AppResult<()> {
    let rows: Vec<(Uuid, String, String, Vec<String>)> = sqlx::query_as(
        r#"
        SELECT id, url, secret, events
        FROM webhooks
        WHERE project_id = $1 AND is_active = TRUE
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;

    let body = json!({
        "event": event,
        "delivered_at": Utc::now(),
        "payload": payload,
    });
    let body_bytes = serde_json::to_vec(&body).unwrap_or_default();
    let client = reqwest::Client::new();

    for (webhook_id, url, secret, events) in rows {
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
        .fetch_one(&state.db)
        .await?;

        let signature = sign_payload(&secret, &body_bytes);
        let mut last_error = String::new();
        let mut status = "failed";
        let mut response_code: Option<i32> = None;
        let mut attempts = 0;

        for attempt in 1..=3 {
            attempts = attempt;
            match client
                .post(&url)
                .header("Content-Type", "application/json")
                .header("X-Suitrun-Signature", &signature)
                .header("X-Suitrun-Event", event)
                .body(body_bytes.clone())
                .send()
                .await
            {
                Ok(resp) => {
                    let code = resp.status().as_u16() as i32;
                    response_code = Some(code);
                    if resp.status().is_success() {
                        status = "delivered";
                        last_error.clear();
                        break;
                    }
                    last_error = format!("HTTP {code}");
                }
                Err(e) => {
                    last_error = e.to_string();
                }
            }
            if attempt < 3 {
                tokio::time::sleep(std::time::Duration::from_millis(200 * attempt as u64)).await;
            }
        }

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
        .bind(&last_error)
        .bind(response_code)
        .execute(&state.db)
        .await?;
    }

    Ok(())
}

pub async fn ping_webhook(state: &AppState, webhook_id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, String, String, Uuid)> = sqlx::query_as(
        r#"SELECT id, url, secret, project_id FROM webhooks WHERE id = $1"#,
    )
    .bind(webhook_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((_, _, _, project_id)) = row else {
        return Err(AppError::NotFound);
    };
    deliver_event(
        state,
        project_id,
        "webhook.ping",
        json!({ "webhook_id": webhook_id }),
    )
    .await?;
    Ok(json!({ "ok": true, "event": "webhook.ping" }))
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
}
