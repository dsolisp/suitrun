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

## Visual diff + local VLM (optional)

Upload two screenshots on a result with artifact `kind` **`baseline`** and **`actual`**. When both exist, a `visual_triage` job runs a deterministic pixel diff (`image` crate). Identical / below-threshold diffs store `no_change` and **do not** call a model. On a real change, Suitrun crops the changed region (padded, downscaled) and asks the same OpenAI-compatible adapter (vision content parts). Suggested local models: `qwen2.5vl:7b` or `qwen3-vl:8b` via Ollama (`SUITRUN_AI_*`).

Verdicts: `no_change` | `regression` | `noise`. Stored on `result_visual_triage` and returned on `GET /api/v1/results/{id}` as `visual` (`effective_verdict` prefers a human override). Override: `POST /api/v1/results/{id}/visual/override`. When `SUITRUN_AI_ENABLED` is off, the pixel diff still runs and stores a diff-only row (null model verdict). **Never** auto-pass/fail from the VLM or the pixel assist — result status is unchanged.

## AI draft case

`POST /api/v1/ai/draft-case` calls the **same** OpenAI-compatible adapter as triage (`SUITRUN_AI_*`).

Request: `title`, optional `context`, optional `requirement_id` (requirement title + description are appended to the prompt), optional `similar_cases` (`title` / `summary`).

Response: `title`, `summary`, `preconditions`, `steps` (`action` / `expected`), plus `source` (`model`) and `model`.

The route never inserts or updates cases. The case editor remains the approval step. When `SUITRUN_AI_ENABLED` is off (or the model call fails), the API returns **503** with `code: unavailable` — there is no stub template.

The SPA does not call this route yet (`rg` over `apps/web/src` finds no `/ai/draft-case`, `draftCase`, or “Draft with AI” wiring in `RepositoryPage.tsx` / `CaseEditorPage.tsx`). Clients can use the OpenAPI path directly until a UI entry point is added.

## Spec-to-test with Playwright agents (docs-only)

Suitrun does not ship a `suitrun gen` command. After a human saves a case, use the existing export surfaces and Playwright Test Agents so generated tests stay tied to the case `external_key`.

### 1. Export an approved case into `specs/`

Fetch the case (HTTP or MCP) and write a Markdown plan under the Playwright repo's `specs/` folder. Keep the case `external_key` in the plan (title line or a front-matter / comment block) so the generator can tag tests.

```bash
# HTTP
curl -sS -H "Authorization: Bearer $SUITRUN_TOKEN" \
  "$SUITRUN_URL/api/v1/cases/$CASE_ID"

# MCP (cases.view): find_cases with q=<external_key or title>
```

Example plan sketch (`specs/login-saved-session.md`):

```markdown
# Login with saved session
external_key: DEMO-12

## Preconditions
User has a valid session cookie.

## Steps
1. Open /account — expect profile header
2. Click Sign out — expect login form
```

### 2. Initialize Playwright agents

In the test repository (Playwright ≥ 1.56):

```bash
npx playwright init-agents --loop=claude   # or vscode | codex | opencode
```

This registers planner / generator / healer definitions and `npx playwright run-test-mcp-server`. Re-run after Playwright upgrades.

### 3. Planner → generator → `external_key`

- **Planner** can refine or expand the Markdown plan in `specs/`.
- **Generator** turns the plan into tests under `tests/`. Instruct it (or seed fixtures) so each generated test records the Suitrun `external_key` — for example as the Playwright test title annotation, a `testInfo.annotations` entry, or the JUnit `classname.name` / custom reporter field your CI already maps to `case_external_key`.

Suitrun matching on ingest prefers `case_external_key`, then case title (`match: external_key_then_title`). See [`ci-integration.md`](ci-integration.md).

### 4. Results return via existing bulk import

CI keeps using `suitrun-cli results import-junit` / `import-playwright` or `POST /api/v1/runs/{id}/results/bulk`. Rows whose `case_external_key` equals the case key match that case; no new ingest path is required.

### 5. Healer patches stay in the test repo

The **healer** repairs locators / waits (or marks `test.fixme()` when the app looks broken). Treat healer output as a **reviewable diff** in the test repository. Suitrun never rewrites tests on disk from the server.

Limits: the healer may not fix true flakes or product bugs; a green healed test can still hide an app regression. Keep human review on healer PRs.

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
| `recommend_cases_for_diff` | `cases.view` | Shadow-mode case ranking for a changed-file list ([`pr-test-selection.md`](pr-test-selection.md)) |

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
