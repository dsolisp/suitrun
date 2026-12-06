# PR test selection (shadow mode)

Experimental. Suitrun can rank cases for a changed-file list using path/name tokens, `requirement_cases` links, and historical failure counts. It never skips, cancels, or fails tests.

## Surfaces

| Surface | How |
|---------|-----|
| REST | `POST /api/v1/projects/{project_id}/recommend` with `{ "changed_files": [...], "run_id"?: uuid }` (`cases.view`) |
| CLI | `suitrun-cli recommend --project-id … --file path …` (also reads newline paths from stdin when piped, e.g. `git diff --name-only`) |
| MCP | `recommend_cases_for_diff` (same payload fields) |

Response: ranked `recommendations` (`case_id`, `external_key`, `title`, `score`, `reasons`), `risk_notes` for uncovered path prefixes, and optional `recall` when `run_id` is set.

Reason codes: `path_token`, `requirement_link`, `failure_history`.

## Shadow recall (stateless)

Pass a completed Suitrun `run_id`. Scoring excludes failure history from that run onward. Recall is:

```
hit / total
```

where `total` is distinct failed cases in that run and `hit` is how many of those appear in the recommendation. Missed cases are listed under `recall.missed`. Nothing is stored server-side.

## Threshold before “run this subset”

Treat this as report-only until shadow recall is measured on real project history. A practical gate before offering an optional subset mode: **recall ≥ 0.9 on a representative sample of PRs** (and review risk notes for false confidence). Until then, CI should keep running the full suite.

## Example GitHub Action (report only)

```yaml
# Report-only — does not change which tests run.
- name: Suitrun recommend (shadow)
  env:
    SUITRUN_URL: ${{ secrets.SUITRUN_URL }}
    SUITRUN_TOKEN: ${{ secrets.SUITRUN_TOKEN }}
    SUITRUN_PROJECT_ID: ${{ secrets.SUITRUN_PROJECT_ID }}
  run: |
    git fetch origin "${{ github.base_ref }}" --depth=1
    git diff --name-only "origin/${{ github.base_ref }}"...HEAD \
      | cargo run -p suitrun-cli -- recommend \
          --url "$SUITRUN_URL" \
          --token "$SUITRUN_TOKEN" \
          --project-id "$SUITRUN_PROJECT_ID"
```

Optional: pass `--run-id` after the suite finishes to print recall against that run.
