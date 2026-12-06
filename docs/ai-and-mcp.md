# Optional AI assist and MCP

## LLM cluster labeling (optional)

After clustering, Suitrun can ask an OpenAI-compatible chat endpoint to suggest a label per failure cluster (`product_bug`, `automation_issue`, `environment`, `flaky`) with grounded evidence quotes. Defaults target local Ollama. The model never changes result status, skips tests, or files defects.

| Variable | Default | Notes |
|----------|---------|-------|
| `SUITRUN_AI_ENABLED` | `false` | Kill switch. When off or unreachable, clusters still exist and `label_status` stays `pending`. |
| `SUITRUN_AI_BASE_URL` | `http://127.0.0.1:11434/v1` | Any OpenAI-compatible base URL (Ollama `/v1`). |
| `SUITRUN_AI_MODEL` | `gpt-oss:20b` | Swappable. Measure on your gold set before trusting rankings. |
| `SUITRUN_AI_API_KEY` | empty | Optional bearer token. |
| `SUITRUN_AI_TIMEOUT_SECS` | `60` | Per-request timeout on the shared HTTP client. |
| `SUITRUN_TRIAGE_SHADOW` | `false` | Store model rows as `shadow` so they are not the default UI label. |

Suggestions are cached by `(error_signature, model, prompt_version)`. Humans override with `POST /api/v1/clusters/{id}/override`; the API's `effective_label` prefers the latest human row, else the latest non-shadow model row. Both model labels and overrides write `audit_events`.

Read clusters (with effective labels) via `GET /api/v1/runs/{id}/clusters` and `GET /api/v1/clusters/{id}`.

## AI draft (optional)

`POST /api/v1/ai/draft-case` returns a draft case (title, summary, steps) for the given title.

This is a **provider-agnostic stub**. It does not call an external model. Wire your own adapter behind the same route (OpenAI, Anthropic, local Ollama, etc.) without making Suitrun depend on any vendor.

UI entry point: repository “Draft with AI” (when connected).

## MCP surface

Suitrun exposes a minimal machine-readable tool list:

- `GET /api/v1/mcp/tools`
- `POST /api/v1/mcp/call` with `{ "name": "...", "arguments": { ... } }`

Built-in tools: `list_projects`, `list_cases`, `list_runs`. Extend as the REST API stabilizes. Agents should prefer the OpenAPI REST surface for full fidelity.
