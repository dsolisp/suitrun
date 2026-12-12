<p align="center">
  <img src="docs/assets/icon.png" alt="Suitrun" width="96" height="96" />
</p>

<h1 align="center">Suitrun</h1>

<p align="center">
  Self-hosted test management for QA teams: manual runs and CI results share one case catalog, with failure triage on top.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#docs">Docs</a> ·
  <a href="#license">License</a>
</p>

<p align="center">
  <img alt="License" src="https://img.shields.io/badge/license-Apache%202.0-0F6E6A?style=flat-square" />
  <img alt="Stack" src="https://img.shields.io/badge/stack-Rust%20%2B%20React-14161C?style=flat-square" />
  <img alt="API" src="https://img.shields.io/badge/API-OpenAPI%203-2BB5AE?style=flat-square" />
  <a href="https://codespaces.new/dsolisp/suitrun"><img alt="Open in GitHub Codespaces" src="https://github.com/codespaces/badge.svg" /></a>
</p>

---

## Quick start

**Try it in the browser (no local Docker):** open a [Codespace](https://codespaces.new/dsolisp/suitrun). The first start builds the image, roughly 10–20 minutes on the free 2-core machine; later starts are fast (`docker compose up -d` for db, app, worker) and forward port **8080**. Sign in with `admin@suitrun.local` / `adminadmin`.

From a clone (builds via `docker-compose.override.yml`):

```bash
docker compose up --build
```

On a clean host without a Rust toolchain, pull the published multi-arch image (`ghcr.io/dsolisp/suitrun`):

```bash
export SUITRUN_VERSION=0.1.0   # optional; defaults to :latest
docker compose -f docker-compose.yml pull
docker compose -f docker-compose.yml up -d
```

New GHCR packages start **private** until you set package visibility to Public in GitHub → Packages. Production TLS: [`docs/deployment.md`](docs/deployment.md).

Open [http://localhost:8080](http://localhost:8080).

| | |
|---|---|
| Admin (`SUITRUN_ENV=dev` only) | `admin@suitrun.local` / `adminadmin` |
| Swagger | [http://localhost:8080/docs](http://localhost:8080/docs) |
| Health | `GET /api/v1/health` |

`docker compose` sets `SUITRUN_ENV=dev` so the local password works. Outside `dev`/`test`, `suitrun serve` refuses a default or short admin password — set `SUITRUN_ADMIN_PASSWORD` before production. Step-by-step: [`docs/getting-started.md`](docs/getting-started.md).

## How it works

1. **Write cases** in the repository (folders, steps, stable `external_key` for CI matching).
2. **Open a run** and execute in the UI, or push results from CI with the GitHub Action / `suitrun-cli` (JUnit / Playwright, including screenshots and traces).
3. **Close the run.** A background worker clusters failures and stores flake stats. Nothing is skipped or quarantined automatically.
4. **Triage** the clusters (see [screenshot](#screenshots)): optional local LLM suggests labels; a human overrides. Defect / quarantine entries are suggestions only.
5. **Visual check** when a result has `baseline` + `actual` images: pixel diff first, optional VLM on crops; result status stays unchanged.
6. **Agents and PRs** can query Suitrun over MCP or get a report-only case ranking for a changed-file list.

### Report results from CI

The action only ships the CLI client, so it needs a running Suitrun server that the runner can reach. See [`docs/ci-integration.md`](docs/ci-integration.md#prerequisite).

```yaml
- name: Report to Suitrun
  if: always()   # still report when tests failed
  uses: dsolisp/suitrun@v0.1.0
  with:
    url: ${{ secrets.SUITRUN_URL }}
    token: ${{ secrets.SUITRUN_TOKEN }}
    project-id: ${{ secrets.SUITRUN_PROJECT_ID }}
    format: junit
    file: reports/junit.xml
```

Inputs, outputs, and the CLI path: [`docs/ci-integration.md`](docs/ci-integration.md).

## Features

- **Repository** — Keep the case catalog versioned with steps, folders, and attachments so manual and automated work share one source of truth. [Getting started](docs/getting-started.md)
- **Runs** — Bundle the cases you will execute, walk them in the UI with live updates, and close when the cycle is done so triage can start. [Getting started](docs/getting-started.md)
- **Planning** — Group cases into plans and milestones, and link requirements, so coverage and release scope stay visible next to execution.
- **CI ingest** — Report JUnit or Playwright JSON from GitHub Actions with the Suitrun Action (pin a published `v*` tag) or `suitrun-cli`, including artifacts, without a separate TMS sync. [CI integration](docs/ci-integration.md) · [Import formats](docs/import-formats.md)
- **Failure triage** — After close, Suitrun groups the same failure signature into clusters and records flake rates so you review once per pattern instead of every red row. Labels, defect links, and quarantine notes are human-driven suggestions; they never change result status. [Triage](docs/triage.md)
- **Optional local LLM labels** — With AI enabled (Ollama by default), the worker can suggest a label per cluster. Model output is optional, auditable, and overridable; it does not pass/fail tests. [Local AI](docs/local-ai.md) · [Evaluation / shadow mode](docs/triage-evaluation.md)
- **Visual triage** — Upload baseline and actual screenshots on a result. Suitrun diffs pixels first and can ask a local vision model on the crop; verdicts are assistive only. [Visual triage](docs/visual-triage.md)
- **MCP for agents** — Streamable HTTP tools for lookup, result ingest, and draft triage suggestions (Cursor / Claude). [MCP](docs/mcp.md) · [agent skills](docs/agents/)
- **AI draft-case** — Ask the same OpenAI-compatible endpoint for a draft title, summary, and steps; the API never writes a case until a human saves it. [Draft case](docs/draft-case.md)
- **PR test selection** — Rank cases for a list of changed files (report only). It never skips or fails CI jobs. [PR test selection](docs/pr-test-selection.md)
- **Integrations** — Scoped API tokens, HMAC webhooks (JSON / Slack / Discord), and TestLink / TestRail importers for wiring Suitrun into the rest of the toolchain. [CI integration](docs/ci-integration.md) · [Webhooks](docs/webhooks.md) · [Import formats](docs/import-formats.md)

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
| [Deployment](docs/deployment.md) | Production compose behind Caddy (HTTPS, post-quantum key exchange) |
| [CI integration](docs/ci-integration.md) | GitHub Action, tokens, JUnit / Playwright |
| [Import formats](docs/import-formats.md) | JUnit mapping, dry-run / strict |
| [Triage](docs/triage.md) | Clusters, labels, override, flake |
| [Local AI](docs/local-ai.md) | Ollama, models, `SUITRUN_AI_*` |
| [MCP](docs/mcp.md) | Cursor / Claude, tools + scopes |
| [Agent skills](docs/agents/) | Cursor rule + Claude skill |
| [Draft case](docs/draft-case.md) | `POST /ai/draft-case` |
| [PR test selection](docs/pr-test-selection.md) | Shadow recommend |
| [Visual triage](docs/visual-triage.md) | Baseline / actual + VLM |
| [Triage evaluation](docs/triage-evaluation.md) | Gold set + shadow mode |
| [SAML / OIDC](docs/saml-oidc.md) | OIDC login (PKCE) / SAML via IdP |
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
