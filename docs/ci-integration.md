# CI integration

Suitrun accepts automated results over HTTP with scoped API tokens. Typical flow:

1. Create a scoped token
2. Create (or reuse) a run that contains the cases you will execute
3. Run your test suite and produce JUnit XML
4. Import results with `suitrun-cli` (`--strict` fails on unmatched cases)

## 1. Create a CI token

Log in once (or use an existing session token) and mint a long-lived API token:

```bash
# Session token from POST /api/v1/auth/login
export SESSION="$TOKEN"

cargo run -p suitrun-cli -- auth create-token \
  --url http://localhost:8080 \
  --token "$SESSION" \
  --name github-actions \
  --scopes results.write,runs.write,cases.read
```

Store the returned `token` as `SUITRUN_TOKEN`. A token with only `results.write` can ingest results and cannot delete projects.

## 2. Create a run

```bash
curl -sS -X POST "$SUITRUN_URL/api/v1/projects/$PROJECT_ID/runs" \
  -H "Authorization: Bearer $SUITRUN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"ci-'"$(date +%Y%m%d)"'","include_all":true}'
```

Save the run `id` as `SUITRUN_RUN_ID`. Cases must exist with `external_key` values that match JUnit `classname.name`, or titles that match the testcase `name` (fallback).

## 3. Import JUnit

```bash
cargo run -p suitrun-cli -- results import-junit \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file target/surefire-reports/TEST.xml \
  --dry-run
```

Dry-run returns `matched` / `unmatched` without writing. Then:

```bash
cargo run -p suitrun-cli -- results import-junit \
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
cargo run -p suitrun-cli -- results import-junit \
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

cargo run -p suitrun-cli -- results import-playwright \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file playwright-report.json \
  --strict \
  --idempotency-key "gha-$GITHUB_RUN_ID-pw"
```

Screenshots, traces, and videos referenced by the report are uploaded to `POST /api/v1/results/{id}/artifacts` (64 MiB). The bulk response includes `created_results[].result_id` for that. To attach a file to a result you already have:

```bash
cargo run -p suitrun-cli -- results upload-artifact \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --result-id "$RESULT_ID" \
  --kind screenshot \
  --file test-results/failure.png
```

`--dry-run` still writes nothing, including artifacts. `--no-artifacts` imports rows and skips files.

## Matching rules

`POST /api/v1/runs/{id}/results/bulk` accepts the same optional evidence fields as `POST /api/v1/tests/{id}/results` (`env`, `commit_sha`, `branch`, `attempt`, `raw_failure`, `error_signature`). Existing clients that send only `status`, `comment`, and `elapsed_ms` are unchanged. Per-result screenshots and traces use `POST /api/v1/results/{id}/artifacts` (`kind` + `file`, 64 MiB). See [import-formats.md](import-formats.md).

`POST /api/v1/runs/{id}/results/bulk` uses `match: "external_key_then_title"`:

1. `test_id` if provided
2. Exact `case_external_key`
3. Case-insensitive exact `case_title` within the run

## Frameworks

Any runner that emits JUnit XML works (pytest, Jest, Playwright junit reporter, surefire). Playwright's JSON reporter is a separate command, `results import-playwright`, and is what carries traces and screenshots. For custom HTTP clients use `@suitrun/api-client` or the OpenAPI spec at `/api-docs/openapi.json` (Swagger UI: `/docs`). The bulk response field `created_results` lists `{index, result_id, key}` for rows that were inserted.

## Example workflow

See [`.github/workflows/suitrun-results-example.yml`](../.github/workflows/suitrun-results-example.yml).

## Close the run

After ingest, close the run so Suitrun enqueues one `triage` job:

```bash
curl -sS -X PUT "$SUITRUN_URL/api/v1/runs/$SUITRUN_RUN_ID" \
  -H "Authorization: Bearer $SUITRUN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"status":"closed"}'
```

The job is processed by a separate worker process (`suitrun worker`), including the `worker` service in Docker Compose. Run it locally with `cargo run -p suitrun -- worker`. A repeated close while the job is still `pending` or `running` does not enqueue a second one. The `triage` handler normalizes stacks, writes `error_signature`, upserts `result_clusters` / `result_cluster_members`, and stores flake stats (data only; nothing is skipped or quarantined). When `SUITRUN_AI_ENABLED=true`, it also requests structured LLM labels via an OpenAI-compatible endpoint (see [ai-and-mcp.md](ai-and-mcp.md)); model failures leave clusters unlabeled. Read clusters with `GET /api/v1/runs/{id}/clusters` and `GET /api/v1/clusters/{id}`; override with `POST /api/v1/clusters/{id}/override`.
