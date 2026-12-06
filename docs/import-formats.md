# Import formats

## TestLink XML

`POST /api/v1/imports/testlink-xml` with multipart field `file` and form field `project_id`.

Parses suite/case oriented TestLink XML exports into Suitrun folders and cases (best-effort). Executions and builds are not imported in M2.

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

The JUnit CLI still flattens failure text into `comment`. Sending `raw_failure` separately is an API contract; the CLI parser is a follow-up.

## Result evidence

`POST /api/v1/tests/{id}/results` and each item of `POST /api/v1/runs/{id}/results/bulk` accept optional fields. A client that sends only `status`, `comment`, and `elapsed_ms` still works. Omitted fields are stored as null. Blank strings for the text fields are stored as null.

| Field | JSON type | Meaning |
| --- | --- | --- |
| `env` | string | Environment name |
| `commit_sha` | string | Commit under test |
| `branch` | string | Branch or ref |
| `attempt` | integer | Retry number. `1` is the first execution. `0` is accepted. Negative values are rejected. |
| `raw_failure` | object | `{ "type", "message", "stack", "stdout", "stderr" }`. This is the runner payload, separate from the human `comment`. |
| `error_signature` | string | Optional fingerprint. Clustering fills this later when the client omits it. |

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

Case and step uploads are unchanged: `POST /api/v1/attachments` with `owner_type` `case` or `step`.
