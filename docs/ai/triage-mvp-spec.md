# Triage MVP spec: local-first failure triage + MCP

| | |
|---|---|
| Status | Draft for review |
| Written | 2026-12-05 |
| Scope | Design only. No code in this change. |
| Tracking | Epic issue "AI roadmap: local-first failure triage + MCP" (see `docs/ai/README.md` for phase labels) |

## 1. Summary

Suitrun stores test cases, plans, requirements, runs, and CI results in one API-first system. It does not yet explain *why* a run failed, and its AI and MCP surfaces are placeholders.

This spec defines the first AI release:

1. **Richer result data** (evidence: stack, env, commit, branch, attempt, artifacts).
2. **A real job worker** that runs asynchronously after a run closes.
3. **Deterministic failure clustering and flake rate** (no model needed).
4. **Optional LLM labeling** of clusters through an OpenAI-compatible adapter, local Ollama by default, always with evidence and a human override.
5. **A Triage UI** where a person reviews, overrides, and approves actions.
6. **A stateless MCP server** (spec 2026-07-28) so Cursor, Claude, and other agents can read Suitrun data, with draft-only writes.

## 2. Current state and gaps

Observed in the repository at the Dec 4, 2026 public release (4 commits).

### 2.1 What exists

- Rust server (axum, sqlx, Postgres 16), Rust CLI, Vite/React/TypeScript UI, generated OpenAPI TS client, Docker Compose, CI with an OpenAPI drift check.
- Cases (versioned, steps, shared steps), plans, milestones, configurations, runs, tests, results, requirements traceability, custom fields, attachments (case/step), audit events, webhooks (`result.created`, `run.updated`) with delivery logs, idempotency keys.
- Auth: roles, sessions, scoped API tokens (`crates/suitrun-server/src/auth.rs`, `scopes.rs`); OIDC status endpoint; SAML documented as planned.
- CI ingest: `suitrun-cli results import-junit`, and `POST /runs/{id}/results/bulk` with `external_key` then title matching, dry-run, `Idempotency-Key`.

### 2.2 Stubs and gaps

| Area | Finding | Where |
|------|---------|-------|
| AI draft | `POST /api/v1/ai/draft-case` returns canned steps and `"source": "stub"`; calls no model | `crates/suitrun-server/src/api.rs` (`ai_draft_case`), `docs/ai-and-mcp.md` |
| MCP | `GET /api/v1/mcp/tools` and `POST /api/v1/mcp/call` are a hand-rolled "MCP-like" API with three read-only tools. Not the Model Context Protocol. | `api.rs` (`mcp_tools`, `mcp_call`) |
| Worker | `run_worker` logs a job and marks it `done`. No per-kind handlers. | `crates/suitrun-server/src/main.rs` |
| Queue locking | `SELECT ... FOR UPDATE SKIP LOCKED` is executed without a transaction, so the row lock is released immediately. Two workers could claim the same job. | `main.rs` `run_worker` |
| Result data | `results` has `status`, `comment`, `elapsed_ms`, `reporter_id`. No signature, environment, commit, branch, attempt, raw failure, or per-result artifact. | `migrations/20260101000001_init.sql` |
| JUnit import | Failure message and stack are flattened into `comment`. | `crates/suitrun-cli/src/main.rs` |
| Attachments | Owned by case or step (`owner_type`), not by result. | `api.rs` `upload_attachment`, init migration |
| Tests | A few unit tests (CLI, scopes, webhooks). No HTTP integration tests, even though CI already starts Postgres 16. | `.github/workflows/ci.yml` |

## 3. Goals and non-goals

### Goals

- Turn a closed run's failures into a short list of causes, each with visible evidence.
- Keep everything runnable locally and air-gapped.
- Make AI output reviewable, overridable, and auditable.
- Give coding agents (Cursor, Claude) least-privilege, spec-compliant access to Suitrun data.
- Lay the data foundation that later features (spec-to-test, PR test selection, visual triage) can reuse.

### Non-goals (for this MVP)

- Auto-quarantine, auto-skip, or any CI gating based on AI output.
- Re-running tests to confirm flakiness.
- Fine-tuning models, or requiring a GPU in CI.
- Replacing Playwright, Qase, TestRail, ReportPortal, or visual-testing platforms.
- Implementing the unreleased MCP revision (2026-12-15 is scheduled and not final).
- A full 40-tool MCP catalog.

## 4. Product ideas considered

1. **Suitrun Triage** (MVP). Local-first failure triage and flake intelligence. *Problem:* QAs spend hours deciding whether 40 failures are three causes, a product bug, a bad test, or an outage. *Fit:* ingest, webhooks, `job_queue`, `result_defects`, `results`/`tests` already exist. *Why it can win:* competing triage lives inside their own product or cloud; this stays self-hosted and shows evidence.
2. **Suitrun MCP** (MVP, phase 3). A real stateless MCP server. *Problem:* coding agents cannot see QA's cases, requirements, or history. *Fit:* replaces the 3-tool stub; reuses scoped tokens.
3. **Spec-to-test pipeline** (later). Requirement/ticket to reviewed case draft to Playwright planner/generator/healer to results back by `external_key`.
4. **Change-aware PR test selection** (later, shadow mode first). Rank cases for a diff; measure recall before trusting it.
5. **Visual + VLM evidence review** (later). Pixel diff first; a local vision model only classifies failed crops.

## 5. Why triage and MCP first

- Triage targets the weakest part of Suitrun (thin result data) and the highest QA pain (post-run analysis).
- Its data model (richer results, artifacts, signatures) is the foundation for ideas 3 to 5.
- MCP on top lets Cursor and Claude query that data, which matches how this team works.
- Both can be built without a cloud service and without changing what a run, case, or result *means*.

## 6. Architecture

```
CI / CLI ingest (JUnit, Playwright JSON, artifacts)
        |
        v
results + result_artifacts (+ env, commit, branch, attempt, raw_failure)
        |
        v   on run close
job_queue -- worker (transactional claim, handlers, retry)
        |
        |- normalize + fingerprint -> clusters
        |- flake rate (history)
        '- LLM label (OpenAI-compatible, Ollama default)
              structured JSON, cached by signature
        |
        v
Triage UI  -- human override, create defect, record quarantine suggestion
        |
        v
Stateless MCP server (2026-07-28) -- read tools + draft-only writes
```

Processing is asynchronous. A model outage must never block ingest, run close, or the UI.

## 7. Data model changes

New forward-only migration(s) after `20260101000002_api_hardening.sql`. Do not edit the init migration.

### 7.1 `results` additions (nullable; old clients unaffected)

| Column | Type | Purpose |
|--------|------|---------|
| `error_signature` | text | Normalized-failure fingerprint (filled by clustering) |
| `env` | text | Environment name (formal environments table can come later) |
| `commit_sha` | text | Commit under test |
| `branch` | text | Branch or ref |
| `attempt` | int | Retry number (1 = first run) |
| `raw_failure` | jsonb | `{ "type", "message", "stack", "stdout", "stderr" }` as reported, separate from the human `comment` |

Index `(error_signature)`, and `(test_id, created_at DESC)` already exists.

### 7.2 `result_artifacts`

`id`, `result_id` (FK cascade), `project_id` (FK cascade), `kind` (`screenshot | trace | video | log | other`), `filename`, `content_type`, `byte_size`, `sha256`, `storage_key`, `uploaded_by`, `created_at`. Reuse the attachment storage directory and hashing in `upload_attachment`.

### 7.3 Triage tables

`result_clusters`: `id`, `run_id` (FK), `project_id`, `signature`, `size`, `representative_result_id`, `representative_text`, `flake_stats` (jsonb), `created_at`, unique `(run_id, signature)`.

`result_cluster_members`: `cluster_id`, `result_id` (unique with cluster).

`cluster_labels`: `id`, `cluster_id` (FK), `source` (`model | human`), `label` (`product_bug | automation_issue | environment | flaky`), `confidence` (0 to 1, null for human), `evidence` (jsonb array of quotes), `rationale`, `suggested_action`, `model` (name + version), `raw_response` (jsonb), `shadow` (bool), `created_by` (user, for human), `created_at`.

The effective label is the latest `human` row, else the latest non-shadow `model` row, else unlabeled. Human rows never delete model rows (audit trail).

Every model label and override also writes an `audit_events` row.

### 7.4 Label cache

`label_cache`: `(signature, model, prompt_version)` unique, `response` jsonb, `created_at`. A cache hit skips the model call.

### 7.5 `job_queue`

No schema change required for the first version beyond ensuring a `running` status is allowed (status is already `TEXT`). Add a unique partial index (or payload-hash key) so one `triage` job per run can be pending at a time.

## 8. Ingest formats

Keep `external_key` then title matching, `--dry-run`, `--strict`, and `Idempotency-Key`.

- **JUnit:** parse failure/error `type`, `message`, body (stack), and `system-out` / `system-err` into `raw_failure`. Keep `comment` a short readable summary. Document in `docs/import-formats.md`.
- **Playwright JSON:** new `results import-playwright` command. Map status, error, `retry` to `attempt`, stdout/stderr, and attachments (screenshot, trace, video) to `result_artifacts`.
- **Context flags:** `--commit-sha`, `--branch`, `--env`, defaulting from `GITHUB_SHA`, `GITHUB_REF_NAME`, and similar when present.
- **Artifacts:** `POST` upload bound to a result (extend `/attachments` with `owner_type=result` or add a dedicated route). Large traces: size limit and a clear error.

## 9. Worker design

- **Claim:** transactional. Either `BEGIN; SELECT ... FOR UPDATE SKIP LOCKED; UPDATE ... SET status='running', locked_at=now(); COMMIT;` or a single atomic `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE SKIP LOCKED) RETURNING`. The claim is committed *before* long work so an LLM call does not hold a DB lock.
- **States:** `pending` to `running` to `done` | `failed`; retryable failure returns to `pending` with `run_at` backoff and `last_error`; stale `running` rows (lock older than a timeout) are reclaimable.
- **Dispatch:** by `kind`. First kind: `triage` with payload `{ "run_id": ... }`.
- **Enqueue:** when a run closes. Idempotent per run.
- **Logs:** job id, kind, attempts, run id, duration, outcome.

## 10. Clustering algorithm (v1, deterministic)

1. Select the run's failed/errored results (including retries; report attempts).
2. Build a canonical string from `raw_failure` type + message + top N stack frames.
3. Normalize volatile tokens: timestamps, UUIDs, hex addresses, ports, temp paths, absolute-path prefixes, line/column numbers, long numeric ids, quoted dynamic values where safe. Document each rule in code.
4. `error_signature = sha256(canonical)`, store the first 16 to 32 hex chars.
5. Group by signature into `result_clusters`. Idempotent: re-running a run's triage upserts, never duplicates.
6. Representative = the result with the shortest clean stack; keep the original (un-normalized) text for display.

Known limits (accepted for v1): different bugs with identical top frames collapse; the same bug with different wording splits. Semantic similarity (pgvector) is a later improvement if the evaluation shows fingerprints are not enough.

### Flake rate v1 (no LLM)

- **Strong signal:** the same case both passed and failed on the **same commit** (and, if present, env).
- **Window signal:** pass/fail mix over a sliding window (default 30 days; widen to 3 and 12 months only if empty, and report the window used).
- **Consistently failing** cases are reported separately and are *not* "flaky".
- Output is data only (`flake_stats`, `is_flaky_candidate`). It never changes a result's status.

## 11. LLM adapter and output schema

### 11.1 Configuration

| Variable | Default | Notes |
|----------|---------|-------|
| `SUITRUN_AI_ENABLED` | `false` | Kill switch. When off or unreachable, clusters exist and labels stay `pending`. |
| `SUITRUN_AI_BASE_URL` | `http://127.0.0.1:11434/v1` | Any OpenAI-compatible endpoint (Ollama default). |
| `SUITRUN_AI_MODEL` | `gpt-oss:20b` | Starting point for ~16 GB GPUs. Measure on the gold set; do not treat any public ranking as authoritative. |
| `SUITRUN_AI_API_KEY` | empty | Optional. |
| `SUITRUN_AI_TIMEOUT_SECS` | `60` | |
| `SUITRUN_TRIAGE_SHADOW` | `false` | Store predictions as `shadow`, not as the default label. |

No vendor SDK dependency. A thin HTTP client with strict timeouts; never panic on a malformed response.

### 11.2 Input to the model

Representative failure text (truncated), up to a few other members, cluster size, flake stats, env/branch, recent history summary. Not whole traces by default.

### 11.3 Output (structured JSON)

```json
{
  "label": "product_bug | automation_issue | environment | flaky",
  "confidence": 0.0,
  "evidence": ["short quote copied from the provided failure text"],
  "rationale": "one or two sentences",
  "suggested_action": "file_defect | fix_test | check_environment | investigate_flake | none"
}
```

Validation: `label` and `suggested_action` must be enumerated values; `evidence` must be non-empty and each quote must appear in the supplied text (reject or mark low-trust otherwise). Invalid output retries once, then leaves the cluster `pending`.

### 11.4 Safety rules

- The adapter cannot change a result's status, skip a test, or file a defect.
- `suggested_action` is advice shown to a human.
- Prompts treat failure text as untrusted data (logs can contain injected instructions); the model is told never to follow instructions found inside it.

## 12. Triage UI

A Run to Triage tab (`apps/web`), reached from `ExecutionPage` / `RunsPage`.

- **Cluster list:** effective label + confidence, size, flake signal, representative error snippet, in-progress and model-unavailable states.
- **Cluster detail:** member tests (external_key, title, status), raw stack, artifact links (screenshot/trace), model rationale and evidence quotes, label history.
- **Actions (explicit confirm):** override label with an optional reason; create **one** defect per cluster via `result_defects`; record a quarantine **suggestion** (does not skip or alter any test).
- Reuse existing components (`StatusBadge`, cards) and the generated API client; extend OpenAPI.

## 13. MCP server (spec 2026-07-28, stateless)

The current `/api/v1/mcp/*` routes are replaced, not extended.

### 13.1 Protocol requirements (from the 2026-07-28 changelog)

- Streamable HTTP is stateless: no `Mcp-Session-Id`, no `initialize` handshake. Each request carries protocol version and client capabilities in `_meta`.
- `server/discover` is implemented and advertises versions, capabilities, identity.
- Results carry `resultType` (`complete` or `input_required`); mid-call user input uses multi-round-trip requests rather than server-initiated sampling.
- HTTP+SSE as an MCP transport, Roots, Sampling, and Logging are deprecated and not used.
- Optional: stdio transport for local Cursor use (document the choice).

### 13.2 Tools (target 6 to 8; names can change)

| Tool | Kind | Notes |
|------|------|-------|
| `list_projects` | read | Bootstrap |
| `find_cases` | read | Search by text, `external_key`, folder; bounded results |
| `get_run` / `list_runs` | read | |
| `list_clusters` / `triage_run` | read | Effective label + evidence |
| `flaky_tests` | read | Flake candidates with window used |
| `get_requirement_coverage` | read | If cheap via `requirement_cases` |
| `report_results` | write (draft) | Default `dry_run: true`; no persistence without explicit confirmation path |
| `create_case_draft` | write (draft) | Returns a proposal; does not publish |

### 13.3 Rules

- Writes are drafts or dry-runs by default. No tool silently files defects, overrides labels, or publishes cases.
- Auth is the existing bearer scoped token; each tool checks its scope.
- Tool descriptions stay short; consider an on-demand help tool if schemas get large.

## 14. Security and scopes

- Reuse `scopes.rs`. Proposed new scopes: `triage.read`, `triage.override`, `artifacts.write`, `mcp.use` (names open; keep least privilege, and update `scopes.rs` tests).
- Artifact uploads: size limits, content-type allowlist for previews, no execution of uploaded content, store outside web root (existing attachment dir pattern).
- Prompt injection: failure logs are untrusted input (see 11.4); no tool outputs are executed.
- Secrets: logs may contain tokens. Provide a redaction step before text is sent to any model (regexes for common token shapes) and before persisting `raw_failure` where feasible. Document that cloud models are opt-in.
- Audit: model labels, overrides, defect creation, and MCP writes produce `audit_events`.
- Rate limiting / concurrency for the model adapter to protect a local GPU.

## 15. Guiding principles

1. **Evidence is always shown.** No label ships without quoted failure text, a log, or an artifact next to it.
2. **Human override is first-class** and audited; overrides take precedence.
3. **"Flaky" never auto-hides a failure.** A historically flaky test can still catch a new bug. Quarantine is a recorded suggestion, not a CI gate.
4. **The model is swappable** (OpenAI-compatible base URL). No vendor lock-in.
5. **Local-first.** Everything works without internet; cloud models are opt-in.
6. **AI writes are drafts** until a person approves.
7. **Measure before trusting.** Shadow mode and a gold set come before any gating.

## 16. Evaluation

- **Gold set:** 50 to 100 failures from real pipelines (redacted), each labeled by a human as `product_bug`, `automation_issue`, `environment`, or `flaky`, with history where available. Committed under a non-ephemeral testdata path, never under a folder named `build`, `dist`, `out`, `target`, or `coverage`.
- **Metrics:** cluster purity / signature collision rate; label accuracy (overall and per class); **false-quarantine rate** (a suggested flaky or hide-style action where a human says product bug).
- **CI:** deterministic clustering fixtures and mocked labels run in CI. No live GPU or network.
- **Shadow mode:** `SUITRUN_TRIAGE_SHADOW=1` stores predictions as non-default, compares with later human overrides, and never alters CI or the default label.
- **Model comparison:** score at least two local models on the gold set; published benchmarks disagree (for example `gpt-oss:20b` versus `qwen3-coder:30b`).

## 17. Rollout phases

| Phase | Label | Content | Exit criteria |
|-------|-------|---------|---------------|
| 1 | `phase-1: data` | Schema + migration; CLI JUnit/Playwright ingest + artifacts; API integration tests in CI; real worker; queue locking fix | A run can be ingested with evidence; worker claims jobs safely and enqueues `triage` on close; integration tests green |
| 2 | `phase-2: triage` | Clustering + flake rate; LLM adapter + labels + override + audit; Triage UI; evaluation + shadow mode | A closed run shows clusters with evidence; overrides persist; eval runs in CI |
| 3 | `phase-3: mcp` | Stateless MCP server, 6 to 8 tools, draft-only writes, Cursor/Claude config docs | Current MCP clients connect with a scoped token; old stub removed or documented as deprecated |
| Later | `later` | Real `ai/draft-case` + Playwright agents; PR test selection (shadow); visual + VLM triage | Separate decisions after phase 2 results |

Feature flags: AI is off by default (`SUITRUN_AI_ENABLED=false`). Clustering and flake data can ship before any model is configured.

## 18. Risks

| Risk | Mitigation |
|------|------------|
| Thin history at first makes flake signals weak | Report the window used; label "insufficient data" rather than guess |
| Local model errors | Assistive only; evidence required; override; shadow mode first |
| "Flaky" hides a real regression | Principle 3; false-quarantine metric; no auto-actions |
| Fingerprints over/under-cluster | Documented fixtures; evaluate; consider embeddings later |
| Prompt injection via logs | Treat as data; strict schema; no tool execution from model output |
| Secrets in logs | Redaction; local-first default |
| MCP spec still moving | Target 2026-07-28; isolate protocol code; revisit when 2026-12-15 is final |
| Worker bugs corrupt jobs | Fix locking first; concurrency tests |
| Few integration tests | API test suite is phase 1, before AI writes |
| Large artifacts | Size limits, retention policy (open question) |

## 19. Open questions

1. Environments: free-text `env` for MVP, or a real `environments` table now?
2. Artifact retention and size caps (traces can be large). Object storage later?
3. Which scopes to add, and should MCP use its own token type?
4. stdio, Streamable HTTP, or both for the first MCP release?
5. Default model: confirm `gpt-oss:20b` against the gold set versus other local models.
6. Should a project-level flake dashboard be in MVP or a follow-up?
7. Redaction: how aggressive before text reaches a model, and before storage?
8. Where does the OpenAI-compatible adapter live (server only, or shared crate for the CLI)?
9. Do we want a config to cap how many clusters are sent to the model per run?

## 20. Sources

All verified in research on 2026-12-05 unless noted.

- Suitrun repository: https://github.com/dsolisp/suitrun
- Playwright Test Agents: https://playwright.dev/docs/test-agents
- Playwright healer agent prompt: https://github.com/microsoft/playwright/blob/main/packages/playwright/src/agents/playwright-test-healer.agent.md
- Playwright agents limits (third-party): https://gaffer.sh/blog/playwright-test-agents-guide/
- MCP 2026-07-28 changelog: https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/changelog.mdx
- MCP specification: https://modelcontextprotocol.io/specification/2026-07-28
- MCP release schedule: https://plan.modelcontextprotocol.io/releases
- Qase MCP server: https://github.com/qase-tms/qase-mcp-server/ and https://docs.qase.io/en/articles/14984302-qase-mcp-server
- Qase Quality Supervisor: https://docs.qase.io/en/articles/16630482-qase-quality-supervisor
- TestRail MCP: https://support.testrail.com/hc/en-us/articles/52764107061012-The-TestRail-MCP
- TestRail AI tools by use case: https://www.testrail.com/blog/ai-test-management-tools-by-use-case/
- Triage tools comparison (vendor blog): https://momentic.ai/blog/ai-test-failure-triage-tools
- ReportPortal clustering (comparison article): https://qualflare.com/compare/qualflare-vs-reportportal/
- Local LLM benchmarks: https://techfuelhq.com/articles/best-local-llm-coding-2026/, https://larsensoren.com/writing/local-agent-bench/, https://zenn.dev/daishiro/articles/local-llm-tool-calling-agent-benchmark?locale=en, https://leanlm.ai/blog/best-local-llm-for-coding
- Visual diff + VLM triage (example): https://github.com/syngrisi/syngrisi/ (search snippet only)
- Test impact analysis examples (not vetted): https://github.com/PramodBasavarajMenasi/siftwise, https://github.com/fluxomize/hunch, https://github.com/Efecancngz/winnow
