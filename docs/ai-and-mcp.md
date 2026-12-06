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

Suggestions are cached by `(error_signature, model, prompt_version)`. Humans override with `POST /api/v1/clusters/{id}/override`; the API's `effective_label` prefers the latest human row, else the latest non-shadow model row. Both model labels and overrides write `audit_events`. Shadow mode never changes result status, files defects, or suggests quarantine on its own.

Read clusters (with effective labels) via `GET /api/v1/runs/{id}/clusters` and `GET /api/v1/clusters/{id}`.

Gold-set format, local eval (`cargo test -p suitrun triage_gold_eval -- --nocapture`), and how to grow fixtures: [`triage-evaluation.md`](triage-evaluation.md).

## AI draft (optional)

`POST /api/v1/ai/draft-case` returns a draft case (title, summary, steps) for the given title.

This is a **provider-agnostic stub**. It does not call an external model. Wire your own adapter behind the same route (OpenAI, Anthropic, local Ollama, etc.) without making Suitrun depend on any vendor.

UI entry point: repository “Draft with AI” (when connected).

## MCP server (2026-07-28 Streamable HTTP)

Suitrun exposes a **spec-compliant** MCP endpoint at `POST /api/v1/mcp` using the official Rust SDK (`rmcp`). Transport is **Streamable HTTP only** (stateless: no `Mcp-Session-Id`, `server/discover` instead of a session `initialize` handshake). There is no stdio transport: Cursor and Claude Desktop connect by URL, so a second local process is unnecessary.

The old stub routes `GET /api/v1/mcp/tools` and `POST /api/v1/mcp/call` were removed (never shipped to production).

**Why 2026-07-28:** it is the current stable MCP revision with stateless Streamable HTTP and `server/discover`. HTTP+SSE is deprecated; the 2026-12-15 draft is not final.

Auth reuses Suitrun bearer tokens (session JWT or scoped API token from `suitrun auth create-token`). The MCP route requires `cases.view` once per request; a token that does not grant it gets HTTP 403.

### Tools (read-only)

| Tool | Scope | Notes |
|------|-------|-------|
| `list_projects` | `cases.view` | Paginated |
| `find_cases` | `cases.view` | `q` (title / external_key ILIKE) and optional folder; bounded |
| `list_runs` | `cases.view` | Paginated by project |
| `get_run` | `cases.view` | |
| `list_clusters` | `cases.view` | Effective labels for a run |
| `flaky_tests` | `cases.view` | Flaky-candidate clusters in a project |
| `get_requirement_coverage` | `cases.view` | Linked-case counts via `requirement_cases` |

### Cursor (`mcp.json`)

```json
{
  "mcpServers": {
    "suitrun": {
      "url": "http://127.0.0.1:8080/api/v1/mcp",
      "headers": {
        "Authorization": "Bearer YOUR_API_TOKEN"
      }
    }
  }
}
```

### Claude Desktop

```json
{
  "mcpServers": {
    "suitrun": {
      "type": "http",
      "url": "http://127.0.0.1:8080/api/v1/mcp",
      "headers": {
        "Authorization": "Bearer YOUR_API_TOKEN"
      }
    }
  }
}
```

Mint a token with at least `cases.read` (alias of `cases.view`):

```bash
suitrun auth create-token --name mcp --scopes cases.read
```
