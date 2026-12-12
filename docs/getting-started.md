# Getting started

Run Suitrun locally, create a project, add cases, and open a run.

## Bring the stack up

From a clone (builds the image via `docker-compose.override.yml`):

```bash
docker compose up --build
```

On a clean host without a Rust toolchain, pull the published image instead:

```bash
# Optional pin; defaults to :latest
export SUITRUN_VERSION=0.1.0
docker compose -f docker-compose.yml pull
docker compose -f docker-compose.yml up -d
```

Image path: `ghcr.io/dsolisp/suitrun:${SUITRUN_VERSION:-latest}`. New GHCR packages start private until package visibility is set to Public. Production TLS setup: [deployment.md](deployment.md).

Open [http://localhost:8080](http://localhost:8080). With `SUITRUN_ENV=dev` the compose file boots:

| | |
|---|---|
| Admin | `admin@suitrun.local` / `adminadmin` |
| Swagger | [http://localhost:8080/docs](http://localhost:8080/docs) |
| Health | `GET /api/v1/health` |

Without Docker: Postgres 16+, `cp .env.example .env`, then:

```bash
cargo run -p suitrun -- migrate
cargo run -p suitrun -- serve
cargo run -p suitrun -- worker   # separate process; polls job_queue
cd apps/web && npm install && npm run dev   # proxies /api → :8080
```

## First project and cases

1. Sign in as the bootstrap admin.
2. Create a project from the dashboard (or `POST /api/v1/projects`).
3. In **Repository**, add folders and cases. Each case needs a stable `external_key` if CI will match by key (recommended).
4. Steps use `action` / `expected`. Attachments can sit on the case or on a step.

## Create a run

From **Runs → Create run**, pick cases (or include all), optionally a plan or milestone, then open the run.

API equivalent:

```bash
curl -sS -X POST "$SUITRUN_URL/api/v1/projects/$PROJECT_ID/runs" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"manual-smoke","include_all":true}'
```

Execute in the UI (status shortcuts on the execution page) or ingest from CI ([ci-integration.md](ci-integration.md)). Close the run when finished so triage can cluster failures ([triage.md](triage.md)).

## Compare two runs

`GET /api/v1/runs/{id}/compare?base={run_id}` (reports.view) diffs tests by `case_id` into `newly_failing`, `fixed`, `still_failing`, `only_in_head`, and `only_in_base`. Both runs must share a project. The run page has a **Compare with…** selector; CLI: `suitrun-cli runs compare --run-id … --base …`.

![Dashboard](assets/screenshots/dashboard.webp)
