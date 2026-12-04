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
