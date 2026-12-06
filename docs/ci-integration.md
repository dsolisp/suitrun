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

`--strict` exits non-zero if any result is unmatched or errored. `Idempotency-Key` prevents double-ingest on job retries (24h window).

## Matching rules

`POST /api/v1/runs/{id}/results/bulk` accepts the same optional evidence fields as `POST /api/v1/tests/{id}/results` (`env`, `commit_sha`, `branch`, `attempt`, `raw_failure`, `error_signature`). Existing clients that send only `status`, `comment`, and `elapsed_ms` are unchanged. Per-result screenshots and traces use `POST /api/v1/results/{id}/artifacts` (`kind` + `file`, 64 MiB). See [import-formats.md](import-formats.md).

`POST /api/v1/runs/{id}/results/bulk` uses `match: "external_key_then_title"`:

1. `test_id` if provided
2. Exact `case_external_key`
3. Case-insensitive exact `case_title` within the run

## Frameworks

Any runner that emits JUnit XML works (pytest, Jest, Playwright junit reporter, surefire). For custom HTTP clients use `@suitrun/api-client` or the OpenAPI spec at `/api-docs/openapi.json` (Swagger UI: `/docs`).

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

The job is processed by a separate worker process (`suitrun worker`), including the `worker` service in Docker Compose. Run it locally with `cargo run -p suitrun -- worker`. A repeated close while the job is still `pending` or `running` does not enqueue a second one. The current `triage` handler records that the run is ready; clustering runs in a later release.
