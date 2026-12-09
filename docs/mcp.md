# MCP server

Suitrun exposes a Streamable HTTP MCP endpoint at `POST /api/v1/mcp` (MCP revision **2026-07-28**, stateless: no `Mcp-Session-Id`). There is no stdio transport — Cursor and Claude connect by URL.

Auth reuses Suitrun bearer tokens (opaque session token or scoped API token). Every request needs `cases.view` (`cases.read`). Write tools require additional scopes; missing scope → HTTP **403**.

## Mint a token

```bash
cargo run -p suitrun-cli -- auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name mcp \
  --scopes cases.read,cases.write,results.write,runs.write
```

Use a narrower set when the agent only needs reads (`cases.read`) or ingest (`cases.read,results.write`).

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

Agent skills/rules: [docs/agents/](agents/).

## Tools

| Tool | Scope | Notes |
|------|-------|-------|
| `list_projects` | `cases.view` | Paginated |
| `find_cases` | `cases.view` | `q` (title / external_key ILIKE), optional folder |
| `list_runs` | `cases.view` | By project |
| `get_run` | `cases.view` | |
| `list_clusters` | `cases.view` | Effective labels for a run |
| `triage_run` | `cases.view` | Run record + clusters page (reuses `get_run` / `list_clusters`) |
| `flaky_tests` | `cases.view` | Flaky-candidate clusters in a project |
| `get_requirement_coverage` | `cases.view` | Linked-case counts |
| `recommend_cases_for_diff` | `cases.view` | Shadow PR ranking ([pr-test-selection.md](pr-test-selection.md)) |
| `similar_failures` | `cases.view` | Embedding neighbors; empty + `disabled` when AI off |
| `report_results` | `results.edit` | Same bulk ingest as REST/CLI (`results.write` token scope) |
| `suggest_cluster_label` | `cases.edit` | Shadow draft only; human override to approve |
| `suggest_cluster_defect` | `cases.edit` | Draft URL in `cluster_defect_suggestions` (not `result_defects`) |
| `suggest_cluster_quarantine` | `cases.edit` | Draft only (`cluster_quarantine_suggestions`); human `POST /clusters/{id}/quarantine` approves CI entries |

Draft tools never merge clusters, change result status, or write approved defect links.
