# Webhooks

Project webhooks (`integrations.manage`) deliver events to an HTTP or HTTPS URL. Create with `POST /api/v1/projects/{project_id}/webhooks`.

## URL rules (SSRF)

Allowed schemes: `http` and `https` only.

Rejected destinations:

- Literal loopback / private / link-local / CGNAT / reserved addresses (and IPv6 equivalents, including mapped / NAT64 / 6to4 forms)
- Host `localhost`
- Destinations whose DNS answers include any blocked address

Delivery uses a no-redirect, no-proxy client and pins resolved addresses so connect cannot rebind after DNS.

## Events

| Event | When |
|-------|------|
| `result.created` | A result row is inserted (single or bulk) |
| `run.updated` | Run fields change (including close) |
| `run.triaged` | Triage job finished clustering (cluster counts available) |
| `webhook.ping` | Manual ping |
| `*` or empty `events` | Match every event |

`run.updated` on close fires **before** clusters exist. Subscribe to `run.triaged` for “triage finished” notifications.

## Formats

| `format` | Body | Signature |
|----------|------|-----------|
| `json` (default) | `{ "event", "delivered_at", "payload" }` | `X-Suitrun-Signature: sha256=…` HMAC of the body |
| `slack` | `{ "text": "…" }` (Slack-escaped; length-capped) | none |
| `discord` | `{ "content": "…", "allowed_mentions": { "parse": [] } }` (≤2000 chars) | none |

Slack/Discord formatters cover `run.triaged` and closed `run.updated` with a short line; other events get `Suitrun event: <name>`. There is no template language. Slack text escapes `&`, `<`, and `>` so `<!channel>` cannot ping.

`PUT /api/v1/webhooks/{id}` takes an `UpdateWebhook` body. Omitting `secret`, `events`, `format`, or `is_active` leaves that stored field unchanged (`COALESCE`). Omitting `is_active` never re-activates a deactivated webhook. Send an empty `events` array to subscribe to all events; send `secret: ""` only when you intentionally clear the signing secret.

## `run.triaged` payload

```json
{
  "run_id": "<uuid>",
  "run_name": "nightly",
  "by_status": { "failed": 2, "passed": 10 },
  "cluster_count": 2,
  "new_signature_count": 1,
  "run_url": "https://suitrun.example/runs/<uuid>/triage"
}
```

`new_signature_count` counts clusters whose signature did **not** appear on an earlier run in the same project (`(created_at, id)` order). Later runs never taint an older run’s count when that older run is re-enqueued.

### Delivery semantics

Enqueue of `run.triaged` is **best-effort** after clustering commits. A failed enqueue is logged at error level and does **not** fail or re-run the triage job (avoids duplicate clustering). When enqueue succeeds, the durable `webhook_delivery` job retries with the usual backoff.
