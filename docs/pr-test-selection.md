# PR test selection (shadow mode)

Experimental. Suitrun can rank cases for a changed-file list using path/name tokens, `requirement_cases` links, historical failure counts, and (when AI is on) semantic similarity via pgvector embeddings. It never skips, cancels, or fails tests.

## Surfaces

| Surface | How |
|---------|-----|
| REST | `POST /api/v1/projects/{project_id}/recommend` with `{ "changed_files": [...], "run_id"?: uuid, "diff_summary"?: string }` (`cases.view`) |
| CLI | `suitrun-cli recommend --project-id … --file path …` (also reads newline paths from stdin when piped, e.g. `git diff --name-only`) |
| MCP | `recommend_cases_for_diff` (same payload fields) |

Response: ranked `recommendations` (`case_id`, `external_key`, `title`, `score`, `reasons`), `risk_notes` for uncovered path prefixes, and optional `recall` when `run_id` is set. When AI is on and `run_id` is set, `recall_token_only` is also returned (token/requirement/history reasons only) so you can compare semantic lift on the same run.

Reason codes: `path_token`, `requirement_link`, `failure_history`, and `semantic` (AI on only).

`diff_summary` is optional and backward-compatible. When AI is off it is ignored and the recommend body is unchanged from the token-only path (no `semantic` reasons, no `recall_token_only`). When AI is on it is concatenated with the changed-file list before embedding.

## Semantic matching (AI on)

Cases get a nullable `embedding vector(768)` (HNSW partial index where non-null). The worker embeds `title` + `external_key` + latest version `summary` via `embeddings::embed_text` when AI is enabled:

- Case create / title update / new version enqueues `case_embed` (never blocks the write).
- `recommend` enqueues a project `case_embed_backfill` for rows still missing embeddings.
- AI off: no column writes, no embed jobs, recommend scoring identical to the token-only path.

Semantic contribution is a capped score from cosine distance (`semantic` reason). Path/requirement/history reasons stay as today.

## Shadow recall (stateless)

Pass a completed Suitrun `run_id`. Scoring excludes failure history from that run onward. Recall is:

```
hit / total
```

where `total` is distinct failed cases in that run and `hit` is how many of those appear in the recommendation. Missed cases are listed under `recall.missed`. Nothing is stored server-side.

With AI on, compare `recall` (all reasons including `semantic`) against `recall_token_only` on the same `run_id` to measure whether embeddings recover failures that path tokens miss.

## Threshold before “run this subset”

Treat this as report-only until shadow recall is measured on real project history. A practical gate before offering an optional subset mode: **recall ≥ 0.9 on a representative sample of PRs** (and review risk notes for false confidence). Until then, CI should keep running the full suite. Apply the same 0.9 gate to any future subset mode whether scoring is token-only or includes `semantic`.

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
