# MCP server

Suitrun exposes a Streamable HTTP MCP endpoint at `POST /api/v1/mcp` (MCP revision **2026-07-28**, stateless: no `Mcp-Session-Id`). There is no stdio transport — Cursor and Claude connect by URL.

Auth reuses Suitrun bearer tokens (session JWT or scoped API token). The route requires `cases.view` once per request (scope alias `cases.read`).

## Mint a token

```bash
cargo run -p suitrun-cli -- auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name mcp \
  --scopes cases.read
```

## Cursor (`mcp.json`)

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

## Claude Code / Claude Desktop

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

## Tools (read-only)

| Tool | Scope | Notes |
|------|-------|-------|
| `list_projects` | `cases.view` | Paginated |
| `find_cases` | `cases.view` | `q` (title / external_key ILIKE), optional folder |
| `list_runs` | `cases.view` | By project |
| `get_run` | `cases.view` | |
| `list_clusters` | `cases.view` | Effective labels for a run |
| `flaky_tests` | `cases.view` | Flaky-candidate clusters in a project |
| `get_requirement_coverage` | `cases.view` | Linked-case counts |
| `recommend_cases_for_diff` | `cases.view` | Shadow PR ranking ([pr-test-selection.md](pr-test-selection.md)) |
