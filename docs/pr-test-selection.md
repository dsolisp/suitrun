# PR test selection (shadow mode)

Experimental. Suitrun can rank cases for a changed-file list using path/name tokens, `requirement_cases` links, historical failure counts, and (when AI is on) semantic similarity via pgvector embeddings. It never skips, cancels, or fails tests.

## Surfaces

| Surface | How |
|---------|-----|
| REST | `POST /api/v1/projects/{project_id}/recommend` with `{ "changed_files": [...], "run_id"?: uuid, "diff_summary"?: string }` (`cases.view`) |
| CLI | `suitrun-cli recommend --project-id … --file path … [--diff-summary "…"]` (also reads newline paths from stdin when piped, e.g. `git diff --name-only`) |
| MCP | `recommend_cases_for_diff` (same payload fields) |

Response: ranked `recommendations` (`case_id`, `external_key`, `title`, `score`, `reasons`), `risk_notes` for uncovered path prefixes, and optional `recall` when `run_id` is set. When AI is on and `run_id` is set, `recall_token_only` is also returned (token/requirement/history reasons only) so you can compare semantic lift on the same run.

Reason codes: `path_token`, `requirement_link`, `failure_history`, and `semantic` (AI on only).

`diff_summary` is optional and backward-compatible. Cap: **2000 characters** after trim (longer input is truncated). The server redacts secrets/tokens before embedding. When AI is off it is ignored and the recommend body is unchanged from the token-only path (no `semantic` reasons, no `recall_token_only`).

## Semantic matching (AI on)

Cases get a nullable `embedding vector(768)` (HNSW partial index where non-null). The worker embeds `title` + `external_key` + latest version `summary` via `embeddings::embed_text` when AI is enabled (text is redacted; fingerprint path-normalization is **not** applied, so multi-segment paths stay intact):

- Case create / **changed** title / **changed** version summary enqueues `case_embed` (never blocks the write). Identical title or unchanged summary does not enqueue.
- A refresh can queue while a prior embed job is still `running` (pending jobs still collapse under one fixed dedupe key; a mid-flight run gets `case_embed:{id}:refresh`).
- `recommend` enqueues a project `case_embed_backfill` (fixed key `case_embed_backfill:{project}`). Each job embeds up to 100 eligible NULL-embedding cases; a full batch schedules a follow-up job after settle. Failures set `embedding_failed_at` and are skipped for **24 hours** (cleared on success or content change) so a brief outage cannot blacklist a case forever.
- AI off: no column writes, no embed jobs, recommend scoring identical to the token-only path.

Semantic scoring (cosine distance via HNSW `ORDER BY embedding <=> $vec LIMIT 100`):

| Constant | Value | Meaning |
|----------|-------|---------|
| Min similarity | **0.35** | Below this, no `semantic` reason |
| Score cap | **15** | Contribution is `round(similarity × 15)`, at least 1 when above the floor |

`failure_history` applies to any recommended case (token and/or semantic). Path `risk_notes` track **token** coverage of changed files only — a semantic-only hit does **not** clear “no coverage for …” notes.

Embed HTTP failures degrade gracefully: token/requirement/history ranking still returns.

## Shadow recall (stateless)

Pass a completed Suitrun `run_id`. Scoring excludes failure history from that run onward. Recall is:

```
hit / total
```

where `total` is distinct failed cases in that run and `hit` is how many of those appear in the recommendation. Missed cases are listed under `recall.missed`. Nothing is stored server-side.

With AI on, compare `recall` (all reasons including `semantic`) against `recall_token_only` on the same `run_id` to measure whether embeddings recover failures that path tokens miss. Without `run_id`, both recall fields are omitted.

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

Optional: pass `--run-id` after the suite finishes to print recall against that run. Optional: `--diff-summary` for a short natural-language hint (AI on).
