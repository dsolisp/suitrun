# Webhooks

Project webhooks (`integrations.manage`) deliver events to an HTTPS URL. Create with `POST /api/v1/projects/{project_id}/webhooks`.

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
| `slack` | `{ "text": "…" }` | none |
| `discord` | `{ "content": "…" }` | none |

Slack/Discord formatters cover `run.triaged` and closed `run.updated` with a short line; other events get `Suitrun event: <name>`. There is no template language.

Outbound delivery keeps the SSRF guard (no private/loopback destinations, no redirects, DNS pin).
