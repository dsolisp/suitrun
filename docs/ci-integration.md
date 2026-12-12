# CI integration

Suitrun accepts automated results over HTTP with scoped API tokens. Prefer the official GitHub Action; use `suitrun-cli` directly when you need more control.

## GitHub Action (recommended)

### Prerequisite

The action only ships `suitrun-cli`, the HTTP client. It does not run Suitrun. You need a running Suitrun server at a URL that GitHub runners can reach. GitHub-hosted runners cannot use `localhost`. For production HTTPS, follow [Deployment](deployment.md) (`docker compose` behind Caddy). For local tryouts, use [Getting started](getting-started.md) (`docker compose up --build`) and expose the server with a tunnel (for example `cloudflared tunnel --url http://localhost:8080`), or use a self-hosted runner on the same machine. Closing the run needs the `worker` running for triage — Docker Compose already includes it.

Pin a published `v*` tag (for example `@v0.1.0`). The action downloads the `suitrun-cli` linux amd64 asset for that same tag (`github.action_ref`), so the Action and CLI versions match. Releases are published by `.github/workflows/release.yml` on `v*` tags.

### Basic use case

1. Create cases whose `external_key` matches JUnit `classname.name`, or whose title matches the testcase `name` (fallback).
2. Mint an API token with scopes `results.write,runs.write` (see [Create a CI token](#1-create-a-ci-token)). Store `SUITRUN_URL`, `SUITRUN_TOKEN`, and `SUITRUN_PROJECT_ID` as repository secrets.
3. In CI: check out, run tests that write a JUnit file, then report with the action. Use `if: always()` so failed tests still upload results.

```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Run tests
        run: |
          # Playwright (writes relative to the config / cwd):
          PLAYWRIGHT_JUNIT_OUTPUT_NAME=reports/junit.xml \
            npx playwright test --reporter=junit
          # Or pytest: pytest --junitxml=reports/junit.xml
      - name: Report to Suitrun
        # Run even when the test step failed — that is when results matter most.
        if: always()
        uses: dsolisp/suitrun@v0.1.0
        with:
          url: ${{ secrets.SUITRUN_URL }}
          token: ${{ secrets.SUITRUN_TOKEN }}
          project-id: ${{ secrets.SUITRUN_PROJECT_ID }}
          format: junit
          file: reports/junit.xml
```

4. What happens next: the action creates a run named `ci-<GITHUB_RUN_ID>` (all project cases), imports the report with commit / branch / attempt from GitHub env, and closes the run (`close-run` defaults to true). Closing enqueues triage; with `suitrun worker` running, failures are clustered for review. `strict` defaults to true and fails the step when any result matches no case (or the ingest returns errors). If the project's **quarantine policy** is on, `strict` also fails when the run still has non-quarantined `failed` tests (`blocking_failures` in the bulk response). Quarantined failures stay visible in the run, triage, and reports — see [triage.md](triage.md).

### Inputs and outputs

**Required:** `url`, `token`, `format` (`junit` or `playwright`), `file`, and either `run-id` or `project-id`.

**Optional:**

| Input | Default | Notes |
|-------|---------|--------|
| `strict` | `true` | Fails on unmatched/errors; with quarantine policy on, also on blocking (non-quarantined) failures |
| `close-run` | `true` | Closes the run after import (enqueues triage) |
| `cli-path` | _(empty)_ | Path to a local executable; skips the release download |
| `comment` | `false` | On `pull_request`, post/update one sticky Suitrun summary comment. Needs `permissions: pull-requests: write`. Comment failures never fail the job. |
| `base-run-id` | _(empty)_ | Optional baseline run for a newly-failing section in the comment |

**Outputs:** `run-id`, `matched`, `unmatched`.

Each step uses a unique idempotency key: `gha-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT-$GITHUB_ACTION`.

Full example workflow: [`.github/workflows/suitrun-results-example.yml`](../.github/workflows/suitrun-results-example.yml).

### PR summary comment

```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    permissions:
      contents: read
      pull-requests: write
    steps:
      # … tests …
      - uses: dsolisp/suitrun@v0.1.0
        if: always()
        with:
          url: ${{ secrets.SUITRUN_URL }}
          token: ${{ secrets.SUITRUN_TOKEN }}
          project-id: ${{ secrets.SUITRUN_PROJECT_ID }}
          format: junit
          file: reports/junit.xml
          comment: true
          # base-run-id: ${{ vars.SUITRUN_MAIN_RUN_ID }}
```

Rendering lives in `suitrun-cli runs summary --format markdown`. For a **closed** run with failures, `--wait-clusters-secs` (default 10) polls until clusters appear or the budget expires; a closed run with **zero** failures skips the wait immediately. Open runs mark triage pending without sleeping. Compare two runs with `suitrun-cli runs compare --run-id … --base …` (`--fail-on-new-failures` exits non-zero on clean regressions).

## 1. Create a CI token

Get `suitrun-cli` from a published `v*` release asset, or build it with `cargo build -p suitrun-cli`. Log in once (or use an existing session token) and mint a long-lived API token:

```bash
# Session token from POST /api/v1/auth/login
export SESSION="$TOKEN"

suitrun-cli auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name github-actions \
  --scopes results.write,runs.write,cases.read \
  --project-id "$PROJECT_ID"
```

Store the returned `token` as `SUITRUN_TOKEN`. The raw secret is shown once and stored only as a SHA-256 hash. Prefer `--project-id` so the token cannot call other projects' routes (multi-team deployments). Omit `--project-id` for a global token (legacy behavior). A token with only `results.write` can ingest results and cannot delete projects. Creating/closing runs needs `runs.write`.

## 2. Create a run (CLI)

```bash
suitrun-cli runs create \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --project-id "$PROJECT_ID" \
  --name "ci-$(date +%Y%m%d)"
```

The create call includes every case in the project (`include_all: true`). Or pass an existing `--run-id` to the action / import commands. Cases must exist with `external_key` values that match JUnit `classname.name`, or titles that match the testcase `name` (fallback).

## 3. Import JUnit

```bash
suitrun-cli results import-junit \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file target/surefire-reports/TEST.xml \
  --dry-run
```

Dry-run returns `matched` / `unmatched` without writing. Then:

```bash
suitrun-cli results import-junit \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file target/surefire-reports/TEST.xml \
  --strict \
  --idempotency-key "gha-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT-$GITHUB_ACTION"
```

`--strict` exits non-zero if any result is unmatched or errored, if an artifact upload fails, or (when `quarantine_policy_enabled` on the project) if `blocking_failures > 0` after ingest. Policy off leaves exit behavior unchanged. `Idempotency-Key` prevents double-ingest of the result rows on job retries (24h window). Artifact bytes are uploaded after that call. A retry that receives the stored bulk response skips a file when the same kind and sha256 are already on the result.

## 4. Commit, branch, environment, attempt

Pass them explicitly, or let the CLI read GitHub Actions / GitLab / generic git variables (see [import-formats.md](import-formats.md)):

```bash
suitrun-cli results import-junit \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file target/surefire-reports/TEST.xml \
  --commit-sha "$GITHUB_SHA" \
  --branch "$GITHUB_REF_NAME" \
  --env ci \
  --attempt "$GITHUB_RUN_ATTEMPT" \
  --strict \
  --idempotency-key "gha-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT-$GITHUB_ACTION"
```

On GitHub Actions the same four values are picked up with the flags omitted. They are stored on each result row. JUnit `system-out` and `system-err` go to `raw_failure`, not to `comment`.

## 5. Live Playwright reporter

`@suitrun/playwright-reporter` streams each finished test to `POST /api/v1/runs/{id}/results/bulk` during the suite so the run page / SSE update before the process exits. It ships a small built-in HTTP client (no runtime `@suitrun/api-client`) and the same `external_key` rules as `import-playwright` ([import-formats.md](import-formats.md)). Requires Node **≥ 20.3**.

**Install:** `@suitrun/playwright-reporter` is not on the public npm registry (and the `@suitrun` scope is not a published org package). From a Suitrun checkout:

```bash
npm run build -w @suitrun/playwright-reporter   # emits packages/playwright-reporter/dist/
```

In another repo, depend on the built package by path (runtime has **no** dependency on `@suitrun/api-client`):

```bash
npm i file:/path/to/suitrun/packages/playwright-reporter
# or in package.json: "@suitrun/playwright-reporter": "file:../suitrun/packages/playwright-reporter"
```

Point Playwright at `@suitrun/playwright-reporter` after that install. Do not `npm i @suitrun/playwright-reporter` from the public registry.

```ts
// playwright.config.ts
import { defineConfig } from '@playwright/test'

export default defineConfig({
  reporter: [
    [
      '@suitrun/playwright-reporter',
      {
        // Or set SUITRUN_URL / SUITRUN_TOKEN / SUITRUN_RUN_ID | SUITRUN_PROJECT_ID
        url: process.env.SUITRUN_URL,
        token: process.env.SUITRUN_TOKEN,
        projectId: process.env.SUITRUN_PROJECT_ID, // creates a run when runId is omitted
        // runId: process.env.SUITRUN_RUN_ID,     // wins over projectId when both set
        batchSize: 10,          // default 10; NaN/Infinity/omitted → 10; else clamp 1..500
        strict: true,           // fail only when Suitrun returns unmatched external_keys
        closeRun: true,         // closes only runs this reporter created (not a shared runId)
        requestTimeoutMs: 5000, // per-request; (0,1) and non-finite → 5000; max 2^31-1
        flushIntervalMs: 2000,  // unref'd timer; same ms clamp
        onEndDeadlineMs: 15000, // wall-clock onEnd wait; drops unsent batches on expiry
        env: process.env.GITHUB_ACTIONS ? 'ci' : undefined,
        commitSha: process.env.GITHUB_SHA,
        branch: process.env.GITHUB_REF_NAME,
      },
    ],
  ],
})
```

Env fallbacks: `SUITRUN_URL`, `SUITRUN_TOKEN`, `SUITRUN_PROJECT_ID`, `SUITRUN_RUN_ID`. Empty/whitespace option values fall through to env. Optional metadata: `env`, `commitSha`, `branch` — trimmed; blank → unset (no automatic CI detection — pass them explicitly as above).

**Shards:** share one `runId` across shards; leave `closeRun` false (default) or omit it — this reporter never closes a caller-supplied `runId`. Close once from CI after all shards finish. `closeRun: true` only closes a run created via `projectId`.

**Reliability:** each batch uses a unique `Idempotency-Key` (`pw-reporter-{runId}-{instanceId}-{seq}`). Transient network/429/5xx errors retry a few times with the same key (honors `Retry-After` seconds when present, capped to 60s); other 4xx is not retried. Any failed or dropped batch marks the flush incomplete (skips `closeRun`, skips `strict`). After consecutive failures, a total-failure cap, or 401/403, a circuit breaker stops further posts and **drops** remaining queued results. `onEnd` waits up to `onEndDeadlineMs` for in-flight flushes; on expiry it logs the dropped count once. Transport/auth failures are logged once and never fail the Playwright run.

**`strict`:** applies only to unmatched `external_key`s returned by Suitrun. Unreachable servers, timeouts, and 401/403 do not fail the suite under `strict`.

**Artifacts:** this reporter posts result rows only. Upload screenshots / traces / videos with `suitrun-cli results import-playwright` (or the GitHub Action) after the suite, or `results upload-artifact` for a known `result_id`.

## 6. Playwright JSON and artifacts

```bash
npx playwright test --reporter=json > playwright-report.json

suitrun-cli results import-playwright \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file playwright-report.json \
  --strict \
  --idempotency-key "gha-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT-$GITHUB_ACTION"
```

Screenshots, traces, and videos referenced by the report are uploaded to `POST /api/v1/results/{id}/artifacts` (64 MiB). The bulk response includes `created_results[].result_id` for that. To attach a file to a result you already have:

```bash
suitrun-cli results upload-artifact \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --result-id "$RESULT_ID" \
  --kind screenshot \
  --file test-results/failure.png
```

Kinds: `screenshot`, `trace`, `video`, `log`, `other`, plus `baseline` / `actual` for visual triage ([visual-triage.md](visual-triage.md)). `--dry-run` still writes nothing, including artifacts. `--no-artifacts` imports rows and skips files.

## Matching rules

`POST /api/v1/runs/{id}/results/bulk` accepts the same optional evidence fields as `POST /api/v1/tests/{id}/results` (`env`, `commit_sha`, `branch`, `attempt`, `raw_failure`, `error_signature`). Existing clients that send only `status`, `comment`, and `elapsed_ms` are unchanged. The bulk JSON body limit is **8 MiB** (HTTP 413 above that). Per-result screenshots and traces use `POST /api/v1/results/{id}/artifacts` (`kind` + `file`, 64 MiB). See [import-formats.md](import-formats.md).

`dry_run: true` matches without writing rows. The response keeps `quarantine_policy_enabled=false` and `blocking_failures=0` even when the project policy is on. An unknown run id with `dry_run` returns **200** with every item unmatched (not 404). `dry_run` ignores `Idempotency-Key` (no lock, lookup, or store). Successful bulk writes emit one `result.created` webhook delivery per inserted row (same payload shape as single-result create) and one `run.updated` with `{ "run_id" }`. Closing a run also emits `run.updated` with `status: closed`; after the triage worker finishes clustering it emits `run.triaged` (see [webhooks.md](webhooks.md)).

`POST /api/v1/runs/{id}/results/bulk` uses `match: "external_key_then_title"`:

1. `test_id` if provided
2. Exact `case_external_key`
3. Case-insensitive exact `case_title` within the run (Unicode-aware `to_lowercase`)

## Frameworks

Any runner that emits JUnit XML works (pytest, Jest, Playwright junit reporter, surefire). For live Suitrun updates during a Playwright suite use `@suitrun/playwright-reporter` (§5). Playwright's JSON reporter plus `results import-playwright` is the batch path that also uploads traces and screenshots. For custom HTTP clients use `@suitrun/api-client` or the OpenAPI spec at `/api-docs/openapi.json` (Swagger UI: `/docs`). The bulk response field `created_results` lists `{index, result_id, key}` for rows that were inserted.

## Close the run

```bash
suitrun-cli runs close \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID"
```

The action does this when `close-run: true` (default). Closing enqueues triage; run `suitrun worker` so clusters and labels are processed. Details: [triage.md](triage.md). LLM labels: [local-ai.md](local-ai.md).
