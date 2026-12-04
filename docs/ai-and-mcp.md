# Optional AI assist and MCP

## AI draft (optional)

`POST /api/v1/ai/draft-case` returns a draft case (title, summary, steps) for the given title.

This is a **provider-agnostic stub**. It does not call an external model. Wire your own adapter behind the same route (OpenAI, Anthropic, local Ollama, etc.) without making Suitrun depend on any vendor.

UI entry point: repository “Draft with AI” (when connected).

## MCP surface

Suitrun exposes a minimal machine-readable tool list:

- `GET /api/v1/mcp/tools`
- `POST /api/v1/mcp/call` with `{ "name": "...", "arguments": { ... } }`

Built-in tools: `list_projects`, `list_cases`, `list_runs`. Extend as the REST API stabilizes. Agents should prefer the OpenAPI REST surface for full fidelity.
