# Triage evaluation (gold set + shadow mode)

Measure clustering and label quality against human-labeled failures before trusting model output.

## Gold set format

Synthetic fixtures under [`testdata/triage-gold/`](../testdata/triage-gold/) as JSONL (one object per line). No secrets or customer PII. The committed set has enough items per class (`product_bug`, `automation_issue`, `environment`, `flaky`) for per-class rates to be readable.

| Field | Required | Notes |
|-------|----------|-------|
| `id` | yes | Stable fixture id |
| `cluster_key` | yes | Expected cluster bucket; items that should fingerprint together share a key |
| `raw_failure` | yes | `{ "type", "message", "stack", "stdout?", "stderr?" }` (same shape as ingest) |
| `log_snippet` | no | Short redacted log excerpt |
| `history` | no | Prior `{ "status", "commit?", "env?" }` rows for flake context |
| `label` | yes | Human label: `product_bug` \| `automation_issue` \| `environment` \| `flaky` |
| `mock_label` | no* | Deterministic stand-in for a model prediction (CI fixtures always set it). Export omits the field when no model label exists — never copies the human label |
| `notes` | no | Why the human chose the label |

\*Committed fixtures always include `mock_label`. Exported files may omit it.

Grow a private set from real pipelines by exporting human overrides (below), reviewing the file before sharing, keeping failure shape, and assigning `cluster_key` + `label` (+ `mock_label` when you want offline label metrics). Do not commit customer data.

## Export human labels from Suitrun

`GET /api/v1/projects/{id}/triage/gold.jsonl` (`cases.view`) returns NDJSON (`application/x-ndjson`) for clusters with a **human** `cluster_labels` row (`source = 'human'`). At most **one line per cluster** (latest human override). Model-only clusters are omitted. Empty projects return **200 with an empty body**. Unknown `project_id` → **404**.

| Query | Notes |
|-------|--------|
| `since` | Optional RFC3339 **or** `YYYY-MM-DD` (UTC midnight). Invalid values → **400** |
| `limit` | Optional; default 1000, max 5000. Values `≤ 0` → **400** |

Each line matches the gold schema: `cluster_key` is the fingerprint, `label` is the latest human label, `mock_label` is the latest model label when present (otherwise omitted), `notes` is the override rationale. Failure text, log snippets, and notes pass through the same triage redaction path used for LLM prompts (Authorization/Bearer, Cookie/Set-Cookie, API keys, tokens, etc.). Review exported files before sharing outside your team.

CLI:

```bash
suitrun-cli triage export-gold \
  --url "$SUITRUN_URL" --token "$SUITRUN_TOKEN" \
  --project-id "$SUITRUN_PROJECT_ID" \
  --out ./gold.jsonl \
  [--since 2026-01-01T00:00:00Z] [--limit 500]
```

## Run the offline eval

Pure Rust metrics (cluster purity, signature collision rate, label accuracy overall/per-class, false-quarantine rate). No GPU, no network:

```bash
cargo test -p suitrun triage_gold_eval -- --nocapture
```

Point either offline or live eval at an exported file with a single override (same `load_jsonl` parser):

```bash
SUITRUN_GOLD_PATH=./gold.jsonl cargo test -p suitrun triage_gold_eval -- --nocapture
```

**Thresholds vs custom exports**

| Gate | Committed fixture | `SUITRUN_GOLD_PATH` export |
|------|-------------------|----------------------------|
| ≥ 10 items | required | relaxed (small exports allowed) |
| Cluster purity = 1 / collision = 0 | always | always |
| Every row has `mock_label` | required (`pairs.len() == items.len()`) | not required; rows without `mock_label` are skipped for label metrics |
| Label accuracy / false-quarantine ≤ 0.25 | asserted (fixture-tuned) | **printed only** — custom exports do not fail on fixture-tuned accuracy / false-quarantine thresholds |

The CI `rust` job runs `cargo test` against the committed fixture. The test fails if clustering regressions split or merge `cluster_key` buckets; it prints metric lines with `--nocapture`.

False-quarantine rate: share of human `product_bug` items whose prediction is `flaky`. The gold eval asserts `false_quarantine_rate ≤ 0.25` on the committed fixture so CI blocks shipping if that set regresses above the bar for the opt-in quarantine policy.

## Benchmark a live model

Opt-in / ignored by default. Runs the real labeling adapter (`suggest_validated` = chat + validate-with-retry) against every gold item.

```bash
SUITRUN_AI_MODEL=<ollama-or-openai-model-id> cargo test -p suitrun triage_gold_eval_live -- --ignored --nocapture
```

Uses `AiConfig::from_env` (same `SUITRUN_AI_*` vars as the server). Default `cargo test` stays offline; this test is `#[ignore]`d unless you pass `--ignored` and set `SUITRUN_AI_MODEL`.

Printed columns:

| Column | Meaning |
|--------|---------|
| `accuracy` | Share of gold items whose validated prediction equals the human `label` |
| `false_quarantine` | Share of human `product_bug` items predicted `flaky` |
| `invalid_json` | Share of items where the model response failed JSON/schema decode (`Decode` / `MissingContent`) |
| `validate_fail` | Share of items where JSON decoded but failed evidence/confidence validation after one retry |
| `latency_ms_p50` / `p95` | Wall-clock time of `suggest_validated` (includes the optional validate retry) |
| `per_class` | Accuracy within each human label class |

HTTP / transport / non-2xx errors **fail the run** (they are not folded into `invalid_json`).

## Live results (this repo)

Hardware for these numbers: Intel Xeon (4 vCPU), ~15 GiB RAM, **CPU only / no GPU**, Ollama on localhost. Gold set size: **n=28**. Values come from `triage_gold_eval_live` on that host after the metric split above (not estimates).

The issue’s suggested pair (`gpt-oss:20b`, `qwen3-coder:30b`) was **not** run here (weights do not fit this VM in reasonable time). That comparison stays **pending**.

| Model | accuracy | false_quarantine | invalid_json | validate_fail | p50 ms | p95 ms | per-class (PB / AI / Env / Flaky) |
|-------|----------|------------------|--------------|---------------|--------|--------|-----------------------------------|
| `qwen2.5:1.5b` | 0.000 | 0.000 | 0.357 | 0.643 | 5987 | 10668 | 0.00 / 0.00 / 0.00 / 0.00 |
| `llama3.2:3b` | 0.321 | 0.000 | 0.036 | 0.286 | 6001 | 12989 | 0.75 / 0.00 / 0.375 / 0.00 |

`llama3.2:1b` did **not** finish a full gold pass: Ollama aborted mid-run with HTTP errors after runaway token generation (thousands of tokens per request). No partial row is recorded.

**Recommended default (from these completed measurements only):** `llama3.2:3b`.

## Shadow mode

`AiConfig.shadow` / `SUITRUN_TRIAGE_SHADOW` ([local-ai.md](local-ai.md)):

| Setting | Effect |
|---------|--------|
| `SUITRUN_TRIAGE_SHADOW=1` (or `true` / `yes` / `on`) | Model rows are stored with `shadow=true` |

Shadow predictions:

- Appear as `label_status: shadow` on cluster APIs
- Are **not** the `effective_label` (human override wins; else non-shadow model; else unlabeled)
- Do **not** change result status, create defects, or create quarantine rows

Compare shadow vs human later by reading `cluster_labels` (`source=model` + `shadow` vs `source=human`).
