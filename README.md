<p align="center">
  <img src="docs/assets/icon.png" alt="Suitrun" width="96" height="96" />
</p>

<h1 align="center">Suitrun</h1>

<p align="center">
  Open-source test management that treats the <strong>run</strong> as the unit of work.<br/>
  Cases, plans, requirements, and CI results live in one API-first stack.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="#api--ci">API &amp; CI</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#docs">Docs</a> ·
  <a href="#license">License</a>
</p>

<p align="center">
  <img alt="License" src="https://img.shields.io/badge/license-Apache%202.0-0F6E6A?style=flat-square" />
  <img alt="Stack" src="https://img.shields.io/badge/stack-Rust%20%2B%20React-14161C?style=flat-square" />
  <img alt="API" src="https://img.shields.io/badge/API-OpenAPI%203-2BB5AE?style=flat-square" />
</p>

---

Suitrun is a TMS you can host yourself. Manual execution and automated pipelines share the same case catalog, scoped tokens, and result ingest path. No vendor lock-in on the schema; the HTTP surface is the contract.

Built for mid-size QA teams that outgrew spreadsheets and refuse to rent another SaaS just to store pass/fail.

## Quick start

```bash
docker compose up --build
```

Open [http://localhost:8080](http://localhost:8080).

| | |
|---|---|
| Admin (`SUITRUN_ENV=dev` only) | `admin@suitrun.local` / `adminadmin` |
| Swagger | [http://localhost:8080/docs](http://localhost:8080/docs) |
| Health | `GET /api/v1/health` |

`docker compose` sets `SUITRUN_ENV=dev` so the local password works. Outside `dev`/`test`, `suitrun serve` refuses a default/missing admin password or JWT secret — set both before production.

## What it does

- **Repository** — versioned cases, steps (action / expected), attachments on case or step.
- **Execution** — create a run, walk tests, record status + evidence; SSE for live updates.
- **Planning** — plans, milestones, requirements with basic traceability.
- **CI ingest** — JUnit XML via CLI; bulk results with `external_key` → title matching, dry-run, and `Idempotency-Key`.
- **Integrations** — scoped API tokens, HMAC webhooks (`result.created` / `run.updated`), TestLink/TestRail importers, optional MCP tools.

| Milestone | Shipped |
|-----------|---------|
| M0 | Monorepo, Docker, migrations, SPA shell, OpenAPI |
| M1 | Auth, cases/versions/steps, runs, attachments, roles, JUnit CLI |
| M2 | Plans, milestones, reports, importers, webhooks |
| M3 | Requirements, OIDC/SAML docs, SSE, MCP, optional AI draft |
| API harden | Scoped tokens, bulk matching + idempotency, TS client, CI cookbook |

## API & CI

Mint a token that can write results and nothing else:

```bash
cargo run -p suitrun-cli -- auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name github-actions \
  --scopes results.write,runs.write,cases.read
```

Push a JUnit file into a run:

```bash
cargo run -p suitrun-cli -- results import-junit \
  --url http://localhost:8080 \
  --token "$SUITRUN_TOKEN" \
  --run-id "$RUN_ID" \
  --file results.xml \
  --strict
```

`--dry-run` lists unmatched cases without writing. `--strict` exits non-zero if anything did not match. `results import-playwright` reads a Playwright JSON report, and both importers send commit, branch, env, attempt, and `raw_failure` when the report or the CI environment has them. See [`docs/import-formats.md`](docs/import-formats.md).

OpenAPI lives in [`openapi/openapi.json`](openapi/openapi.json). Regenerate:

```bash
cargo run -p suitrun -- openapi --out openapi/openapi.json
npm run openapi:generate   # refreshes packages/api-client
```

TypeScript client: [`packages/api-client`](packages/api-client). CI walkthrough: [`docs/ci-integration.md`](docs/ci-integration.md). Example workflow: [`.github/workflows/suitrun-results-example.yml`](.github/workflows/suitrun-results-example.yml).

## Architecture

```
┌─────────────┐     Bearer / scopes      ┌──────────────────┐
│  CI / CLI   │ ───────────────────────► │  suitrun-server  │
│  frameworks │     bulk results         │  axum + Postgres │
└─────────────┘                          └────────┬─────────┘
                                                  │
┌─────────────┐     /api/v1 + SPA        ┌────────▼─────────┐
│  apps/web   │ ◄───────────────────────►│  attachments FS  │
│  Vite React │                          │  webhooks HMAC   │
└─────────────┘                          └──────────────────┘
```

| Path | Role |
|------|------|
| `crates/suitrun-server` | HTTP API, auth, migrations, OpenAPI, webhook delivery |
| `crates/suitrun-cli` | Token minting, JUnit and Playwright result import, artifact upload |
| `apps/web` | Operator UI |
| `packages/api-client` | Generated fetch client from OpenAPI |
| `openapi/` | Committed spec (CI drift-checked) |

## Local development

**Need:** Rust 1.85+, Node 22+, Postgres 16+.

```bash
# DB
createdb suitrun   # or: docker compose up db -d
cp .env.example .env
cargo run -p suitrun -- migrate
cargo run -p suitrun -- serve

# Background jobs (separate process). Default poll is 5 seconds.
cargo run -p suitrun -- worker
# cargo run -p suitrun -- worker --interval-secs 2

# UI (proxies /api → :8080)
cd apps/web && npm install && npm run dev

# HTTP API tests against Postgres (`#[sqlx::test]`; CI sets DATABASE_URL)
export DATABASE_URL=postgres://suitrun:suitrun@127.0.0.1:5432/suitrun
cargo test -p suitrun --test api -- --nocapture
```

`docker compose up` starts Postgres, the API (`app`), and the worker. The worker command is `suitrun worker`. Both processes apply migrations.

Closing a run enqueues one `triage` job:

```bash
curl -sS -X PUT "$SUITRUN_URL/api/v1/runs/$RUN_ID" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"status":"closed"}'
```

A second close while that job is `pending` or `running` does not insert another row. The `triage` handler normalizes failure stacks, writes `error_signature`, upserts clusters, and stores flake stats (data only). With `SUITRUN_AI_ENABLED=true` it also requests structured LLM labels through an OpenAI-compatible endpoint (Ollama by default; see `docs/ai-and-mcp.md`). Model failures leave clusters unlabeled and never change result status. Read clusters with `GET /api/v1/runs/{id}/clusters` and `GET /api/v1/clusters/{id}`; override with `POST /api/v1/clusters/{id}/override`. Unknown kinds are marked `failed`. A retryable handler error is stored on `last_error` and the job is claimed again after 2s, 4s, 8s, then 16s. The fifth failure is terminal.

## Backup

```bash
pg_dump "$DATABASE_URL" > suitrun-$(date +%F).sql
tar czf attachments.tgz -C "$SUITRUN_ATTACHMENT_DIR" .
```

Restore notes: [`docs/backup-restore.md`](docs/backup-restore.md).

## Docs

| Doc | Topic |
|-----|--------|
| [CI integration](docs/ci-integration.md) | Tokens, runs, JUnit, GHA |
| [Import formats](docs/import-formats.md) | JUnit mapping, dry-run / strict |
| [SAML / OIDC](docs/saml-oidc.md) | IdP wiring |
| [AI & MCP](docs/ai-and-mcp.md) | Optional draft + tools |
| [Backup / restore](docs/backup-restore.md) | Postgres + attachments |

Brand assets: [`docs/assets/`](docs/assets/) (`logo.svg`, `logo-wordmark.svg`).

## License

[Apache License 2.0](LICENSE). Clean-room implementation — no TestLink or TestRail code, assets, or branding.
