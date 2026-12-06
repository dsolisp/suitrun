<p align="center">
  <img src="docs/assets/icon.png" alt="Suitrun" width="96" height="96" />
</p>

<h1 align="center">Suitrun</h1>

<p align="center">
  Self-hosted test management. Cases, runs, CI ingest, and failure triage in one API-first stack.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#docs">Docs</a> ·
  <a href="#license">License</a>
</p>

<p align="center">
  <img alt="License" src="https://img.shields.io/badge/license-Apache%202.0-0F6E6A?style=flat-square" />
  <img alt="Stack" src="https://img.shields.io/badge/stack-Rust%20%2B%20React-14161C?style=flat-square" />
  <img alt="API" src="https://img.shields.io/badge/API-OpenAPI%203-2BB5AE?style=flat-square" />
</p>

---

Suitrun is a TMS you host yourself. Manual execution and automated pipelines share the same case catalog, scoped tokens, and result ingest path. The HTTP surface is the contract.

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

`docker compose` sets `SUITRUN_ENV=dev` so the local password works. Outside `dev`/`test`, `suitrun serve` refuses a default/missing admin password or JWT secret — set both before production. Step-by-step: [`docs/getting-started.md`](docs/getting-started.md).

## Features

- **Repository** — versioned cases, steps (`action` / `expected`), folders, attachments
- **Runs** — create a run, execute manually (SSE live updates), close when done
- **Planning** — plans, milestones, requirements with case links
- **CI ingest** — JUnit XML and Playwright JSON via CLI; artifacts; dry-run / strict / idempotency
- **Failure triage** — clustering, flake rate, LLM labels with human override, defect / quarantine suggestions
- **Evaluation** — gold-set metrics in CI; shadow mode for model labels
- **Visual triage** — baseline/actual pixel diff + optional local VLM
- **MCP** — Streamable HTTP tools for Cursor / Claude (`cases.view`)
- **AI draft-case** — OpenAI-compatible draft; human saves the case
- **PR test selection** — shadow ranking of cases for a changed-file list (report only)
- **Integrations** — scoped API tokens, HMAC webhooks, TestLink / TestRail importers

## Screenshots

| Dashboard | Repository |
|:---------:|:----------:|
| ![Dashboard](docs/assets/screenshots/dashboard.webp) | ![Repository](docs/assets/screenshots/repository.webp) |

| Run execution | Triage |
|:-------------:|:------:|
| ![Execution](docs/assets/screenshots/execution.webp) | ![Triage](docs/assets/screenshots/triage.webp) |

| Visual evidence | API docs |
|:---------------:|:--------:|
| ![Visual](docs/assets/screenshots/visual-evidence.webp) | ![Swagger](docs/assets/screenshots/swagger.webp) |

## Docs

| Guide | Topic |
|-------|--------|
| [Getting started](docs/getting-started.md) | First project, cases, run |
| [CI integration](docs/ci-integration.md) | Tokens, JUnit / Playwright, artifacts |
| [Import formats](docs/import-formats.md) | JUnit mapping, dry-run / strict |
| [Triage](docs/triage.md) | Clusters, labels, override, flake |
| [Local AI](docs/local-ai.md) | Ollama, models, `SUITRUN_AI_*` |
| [MCP](docs/mcp.md) | Cursor / Claude, tool list |
| [Draft case](docs/draft-case.md) | `POST /ai/draft-case` |
| [PR test selection](docs/pr-test-selection.md) | Shadow recommend |
| [Visual triage](docs/visual-triage.md) | Baseline / actual + VLM |
| [Triage evaluation](docs/triage-evaluation.md) | Gold set + shadow mode |
| [SAML / OIDC](docs/saml-oidc.md) | IdP wiring |
| [Backup / restore](docs/backup-restore.md) | Postgres + attachments |

OpenAPI: [`openapi/openapi.json`](openapi/openapi.json). TypeScript client: [`packages/api-client`](packages/api-client). Example workflow: [`.github/workflows/suitrun-results-example.yml`](.github/workflows/suitrun-results-example.yml).

Local development (Rust 1.85+, Node 22+, Postgres 16+):

```bash
cp .env.example .env
cargo run -p suitrun -- migrate && cargo run -p suitrun -- serve
cargo run -p suitrun -- worker
cd apps/web && npm install && npm run dev
```

## License

[Apache License 2.0](LICENSE). Clean-room implementation — no TestLink or TestRail code, assets, or branding.
