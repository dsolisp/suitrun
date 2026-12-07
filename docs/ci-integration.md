# CI integration

Suitrun accepts automated results over HTTP with scoped API tokens. Prefer the official GitHub Action; use `suitrun-cli` directly when you need more control.

## GitHub Action (recommended)

```yaml
- uses: dsolisp/suitrun@v1
  with:
    url: ${{ secrets.SUITRUN_URL }}
    token: ${{ secrets.SUITRUN_TOKEN }}
    project-id: ${{ secrets.SUITRUN_PROJECT_ID }}
    format: junit          # or playwright
    file: reports/junit.xml
    # run-id: ...          # alternative to project-id
    # strict: true         # default
    # close-run: true      # default; enqueues triage
```

The action shells out to `suitrun-cli` only (no reimplemented import logic). Commit, branch, env, and attempt come from the CLI’s existing GitHub env detection. The idempotency key is `gha-$GITHUB_RUN_ID`.

**CLI binary:** by default the action downloads the linux amd64 asset from a `cli-v*` GitHub release (see `.github/workflows/release-cli.yml`). Pass `cli-path` to use a binary you already built (required for `uses: ./` in this repo’s CI before/without a release). Optional `version` pins a release tag instead of `latest`.

Outputs: `run-id`, `matched`, `unmatched`.

Full example workflow: [`.github/workflows/suitrun-results-example.yml`](../.github/workflows/suitrun-results-example.yml).

## 1. Create a CI token

Log in once (or use an existing session token) and mint a long-lived API token:

```bash
export SESSION="$TOKEN"

cargo run -p suitrun-cli -- auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name github-actions \
  --scopes results.write,runs.write,cases.read
```

Store the returned `token` as `SUITRUN_TOKEN`. A token with only `results.write` can ingest results and cannot delete projects. Creating/closing runs needs `runs.write`.

## 2. Create a run (CLI)

```bash
suitrun-cli runs create \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --project-id "$PROJECT_ID" \
  --name "ci-$(date +%Y%m%d)" \
  --include-all true
```

Or pass an existing `--run-id` to the action / import commands. Cases must exist with `external_key` values that match JUnit `classname.name`, or titles that match the testcase `name` (fallback).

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
  --idempotency-key "gha-$GITHUB_RUN_ID"
```

`--strict` exits non-zero if any result is unmatched or errored, or if an artifact upload fails. `Idempotency-Key` prevents double-ingest of the result rows on job retries (24h window). Artifact bytes are uploaded after that call. A retry that receives the stored bulk response skips a file when the same kind and sha256 are already on the result.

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
  --idempotency-key "gha-$GITHUB_RUN_ID"
```

On GitHub Actions the same four values are picked up with the flags omitted. They are stored on each result row. JUnit `system-out` and `system-err` go to `raw_failure`, not to `comment`.

## 5. Playwright JSON and artifacts

```bash
npx playwright test --reporter=json > playwright-report.json

suitrun-cli results import-playwright \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file playwright-report.json \
  --strict \
  --idempotency-key "gha-$GITHUB_RUN_ID-pw"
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

`POST /api/v1/runs/{id}/results/bulk` accepts the same optional evidence fields as `POST /api/v1/tests/{id}/results` (`env`, `commit_sha`, `branch`, `attempt`, `raw_failure`, `error_signature`). Existing clients that send only `status`, `comment`, and `elapsed_ms` are unchanged. Per-result screenshots and traces use `POST /api/v1/results/{id}/artifacts` (`kind` + `file`, 64 MiB). See [import-formats.md](import-formats.md).

`POST /api/v1/runs/{id}/results/bulk` uses `match: "external_key_then_title"`:

1. `test_id` if provided
2. Exact `case_external_key`
3. Case-insensitive exact `case_title` within the run

## Frameworks

Any runner that emits JUnit XML works (pytest, Jest, Playwright junit reporter, surefire). Playwright's JSON reporter is a separate command, `results import-playwright`, and is what carries traces and screenshots. For custom HTTP clients use `@suitrun/api-client` or the OpenAPI spec at `/api-docs/openapi.json` (Swagger UI: `/docs`). The bulk response field `created_results` lists `{index, result_id, key}` for rows that were inserted.

## Close the run

```bash
suitrun-cli runs close \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID"
```

The action does this when `close-run: true` (default). Details: [triage.md](triage.md). LLM labels: [local-ai.md](local-ai.md).
