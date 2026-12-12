# Import formats

## TestLink XML

`POST /api/v1/imports/testlink-xml` with multipart field `file` and form field `project_id`.

Parses suite/case oriented TestLink XML exports into Suitrun folders and cases (best-effort). Executions and builds are not imported.

## TestRail CSV

`POST /api/v1/imports/testrail-csv` with multipart `file` and `project_id`.

Expects a header row including a title column (`Title` or `title`). Creates cases under a default import folder.

CLI:

```bash
suitrun-cli cases import-testrail-csv \
  --url http://localhost:8080 \
  --token "$TOKEN" \
  --project-id "$PROJECT_ID" \
  --file cases.csv
```

## JUnit results

```bash
suitrun-cli results import-junit \
  --url http://localhost:8080 \
  --token "$TOKEN" \
  --run-id "$RUN_ID" \
  --file results.xml \
  --dry-run

suitrun-cli results import-junit \
  --url http://localhost:8080 \
  --token "$TOKEN" \
  --run-id "$RUN_ID" \
  --file results.xml \
  --strict \
  --idempotency-key "ci-job-123"
```

Maps `classname.name` → `case_external_key` and `name` → `case_title` (fallback). Matching strategy: `external_key_then_title`. See [ci-integration.md](ci-integration.md).

`<failure>` and `<error>` are stored separately from the human comment:

| XML | Result field |
| --- | --- |
| `type` attribute | `raw_failure.type` |
| `message` attribute | `raw_failure.message` |
| element body | `raw_failure.stack` |
| `system-out` inside the testcase | `raw_failure.stdout` |
| `system-err` inside the testcase | `raw_failure.stderr` |
| `time` | `elapsed_ms` |

`comment` is a short summary (`type: message`, otherwise the first line). The stack and logs are not copied into `comment`. Suite-level `system-out` / `system-err` are ignored. A skipped testcase is imported as `blocked`, with the skip message as `comment`.

Each text field in `raw_failure` is capped at 64 KiB. Longer text is cut and ends with `…[truncated]`. The API redacts common secrets in `raw_failure` before storage and fills `error_signature` for failed results when the client omits it. The triage job recomputes signatures when clustering a closed run.

A testcase property named `attempt` is sent as-is (1 = first run). A property named `retry` is 0-based and stored as `attempt = retry + 1`. An explicit `attempt` wins when both are present.

Surefire `<flakyFailure>` / `<flakyError>` / `<rerunFailure>` / `<rerunError>` become separate failed result rows with `attempt` 1..N. The primary `<failure>` / `<error>` (or a final pass when only flaky elements are present) is attempt N+1. When those elements are present they override a testcase `attempt` / `retry` property for numbering.

Optional context flags apply to every row. Per-test `attempt` / `retry` overrides `--attempt`.

```bash
suitrun-cli results import-junit \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file results.xml \
  --commit-sha "$GITHUB_SHA" \
  --branch "$GITHUB_REF_NAME" \
  --env ci \
  --attempt "$GITHUB_RUN_ATTEMPT" \
  --strict \
  --idempotency-key "ci-job-123"
```

When a flag is omitted the CLI reads, in order:

| Flag | Environment variables |
| --- | --- |
| `--commit-sha` | `GITHUB_SHA`, `CI_COMMIT_SHA`, `GIT_COMMIT` |
| `--branch` | `GITHUB_REF_NAME`, `CI_COMMIT_REF_NAME`, `GIT_BRANCH` |
| `--env` | `SUITRUN_ENV`, `GITHUB_ENVIRONMENT`, `CI_ENVIRONMENT_NAME` |
| `--attempt` | `GITHUB_RUN_ATTEMPT` |

`--branch` strips a leading `refs/heads/` or `refs/tags/`. Empty values are ignored. A negative attempt exits before any HTTP call.

## Playwright JSON

`results import-playwright` reads the Playwright JSON reporter (`playwright test --reporter=json`), not the HTML report and not a blob report.

```bash
suitrun-cli results import-playwright \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --run-id "$SUITRUN_RUN_ID" \
  --file playwright-report.json \
  --strict \
  --idempotency-key "ci-job-123-pw"
```

The same `--dry-run`, `--strict`, `--idempotency-key`, `--no-artifacts`, and context flags as `import-junit` apply.

Each Playwright `results[]` entry becomes one Suitrun result, so a retry is its own row.

| Playwright | Suitrun |
| --- | --- |
| `status` `passed` | `passed` |
| `status` `failed`, `timedOut`, `interrupted` | `failed` |
| `status` `skipped` | `blocked` |
| `retry` (0-based) | `attempt` (`retry + 1`) |
| `duration` | `elapsed_ms` |
| `errors[].message` / singular `error` | `raw_failure.message` and a one-line `comment` |
| `errors[].stack` | `raw_failure.stack` |
| `stdout` / `stderr` (`text`, or base64 `buffer`) | `raw_failure.stdout` / `raw_failure.stderr` |
| attachment `path` or base64 `body` | `result_artifacts` after the result id is known |

`case_title` is the spec title. `case_external_key` joins non-empty parts with ` > `:

`{projectName} > {file} > {describe titles…} > {spec title}`

The ` > ` separator is not escaped: a suite or test title that itself contains ` > ` is indistinguishable from an extra segment after the join. Prefer titles without that substring. The root suite title is omitted when it equals the file name. Example: `chromium > tests/login.spec.ts > login > shows an error banner`. Title matching still uses the spec title alone.

Attachment `name` / content type selects `kind`:

| Signal | `kind` |
| --- | --- |
| name contains `screenshot`, or `image/*` | `screenshot` |
| name contains `trace` | `trace` |
| name contains `video`, or `video/*` | `video` |
| name contains `stdout`, `stderr`, `log`, `error-context`, or `text/*` | `log` |
| anything else | `other` |

Paths are resolved against the report file's directory, then the current working directory. Absolute paths are used as given. `--dry-run` does not read or upload files. `--no-artifacts` posts results only. `--strict` exits non-zero when a referenced file is missing or an upload fails. Without `--strict`, those problems are warnings and the process still exits 0 after a successful bulk post.

A retry with the same `Idempotency-Key` returns the original result ids. The CLI skips an upload when that result already has an artifact with the same `kind` and sha256.

Files larger than 64 MiB are rejected locally with `artifact exceeds 64 MiB limit`.

## Upload one artifact

```bash
suitrun-cli results upload-artifact \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --result-id "$RESULT_ID" \
  --kind trace \
  --file trace.zip
```

`--kind` is `screenshot`, `trace`, `video`, `log`, or `other`. `--content-type` overrides the type guessed from the extension. A file whose sha256 and kind are already stored is skipped.

## Result evidence

`POST /api/v1/tests/{id}/results` and each item of `POST /api/v1/runs/{id}/results/bulk` accept optional fields. A client that sends only `status`, `comment`, and `elapsed_ms` still works. Omitted fields are stored as null. Blank strings for the text fields are stored as null.

| Field | JSON type | Meaning |
| --- | --- | --- |
| `env` | string | Environment name |
| `commit_sha` | string | Commit under test |
| `branch` | string | Branch or ref |
| `attempt` | integer | Retry number. `1` is the first execution. `0` is accepted. Negative values are rejected. |
| `raw_failure` | object | `{ "type", "message", "stack", "stdout", "stderr" }`. This is the runner payload, separate from the human `comment`. |
| `error_signature` | string | Optional fingerprint. When omitted on a failed result with `raw_failure`, the API fills a normalized signature on ingest. The triage job recomputes it when clustering. |

`GET /api/v1/results/{id}` returns the stored row, including those fields.

## Result artifacts

Traces, screenshots, videos, and logs belong to a result, not to a case or step.

```bash
curl -sS -X POST "$SUITRUN_URL/api/v1/results/$RESULT_ID/artifacts" \
  -H "Authorization: Bearer $SUITRUN_TOKEN" \
  -F kind=trace \
  -F file=@trace.zip
```

`kind` is `screenshot`, `trace`, `video`, `log`, or `other`. The file limit is 64 MiB.

`GET /api/v1/results/{id}/artifacts` lists them. `GET /api/v1/results/{id}/artifacts/{artifact_id}` downloads one. `DELETE` on that URL removes the row and the stored bytes.

Case, step, and result uploads use `POST /api/v1/attachments` with `owner_type` `case`, `step`, or `result`.
