# AI draft case

`POST /api/v1/ai/draft-case` calls the same OpenAI-compatible adapter as triage (`SUITRUN_AI_*`, see [local-ai.md](local-ai.md)).

## Request

| Field | Required | Notes |
|-------|----------|-------|
| `title` | yes | Working title |
| `context` | no | Free-text brief |
| `requirement_id` | no | Requirement title + description are appended to the prompt |
| `similar_cases` | no | Array of `{ "title", "summary?" }` |

## Response

`title`, `summary`, `preconditions`, `steps` (`action` / `expected`), plus `source` (`model`) and `model`.

The route never inserts or updates cases. A human still saves the case in the editor (or via the cases API).

When `SUITRUN_AI_ENABLED` is off or the model call fails, the API returns **503** with `code: unavailable` — there is no stub template.

## Spec → Playwright (optional workflow)

Suitrun does not ship a `suitrun gen` command. After you save a case:

1. Export the case (HTTP or MCP `find_cases`) into a Markdown plan under your Playwright repo’s `specs/`, keeping `external_key`.
2. Use Playwright Test Agents (`npx playwright init-agents`) to plan/generate tests tagged with that key.
3. Ingest results with `suitrun-cli results import-junit` / `import-playwright` so `case_external_key` matches ([ci-integration.md](ci-integration.md)).
4. Keep healer patches as reviewable diffs in the test repo — Suitrun never rewrites tests on disk.
