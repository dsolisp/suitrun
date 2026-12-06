# Visual triage

Compare a **baseline** screenshot to an **actual** on the same result. Suitrun runs a deterministic pixel diff first; an optional local VLM classifies crops when the images differ.

## Upload artifacts

Artifact kinds: `baseline` and `actual` (PNG). When both exist on a result, a `visual_triage` job is enqueued (deduped).

```bash
cargo run -p suitrun-cli -- results upload-artifact \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --result-id "$RESULT_ID" \
  --kind baseline \
  --file baseline.png

cargo run -p suitrun-cli -- results upload-artifact \
  --url "$SUITRUN_URL" \
  --token "$SUITRUN_TOKEN" \
  --result-id "$RESULT_ID" \
  --kind actual \
  --file actual.png
```

Same multipart fields work on `POST /api/v1/results/{id}/artifacts`.

## What the job does

1. Pixel diff (`image` crate). Below-threshold / identical → store `no_change`, **no** model call.
2. On a real change → crop the bounding box (padded, downscaled) and ask the OpenAI-compatible vision model (`SUITRUN_AI_*`). Suggested model: `qwen2.5vl:7b` ([local-ai.md](local-ai.md)).
3. Verdicts: `no_change` | `regression` | `noise`. Stored on `result_visual_triage`.

With AI off, the pixel pass still runs and stores a diff-only row (`model_verdict` null). **Result status is never changed** by pixel assist or the VLM.

## Read and override

- `GET /api/v1/results/{id}` includes `visual` (`effective_verdict` prefers a human override).
- Cluster detail also embeds `visual` on members when present.
- Override: `POST /api/v1/results/{id}/visual/override` with `{ "verdict", "rationale?" }`.

The Triage UI shows baseline/actual thumbs and the override control on the cluster panel.

![Visual evidence](assets/screenshots/visual-evidence.webp)
