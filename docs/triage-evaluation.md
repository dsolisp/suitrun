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
| `mock_label` | yes | Deterministic stand-in for a model prediction (CI; no live LLM) |
| `notes` | no | Why the human chose the label |

Grow a private set from real pipelines by redacting tokens (auth headers, hostnames, emails, customer ids), keeping failure shape, and assigning `cluster_key` + `label` + `mock_label`. Do not commit customer data.

## Run the offline eval

Pure Rust metrics (cluster purity, signature collision rate, label accuracy overall/per-class, false-quarantine rate). No GPU, no network:

```bash
cargo test -p suitrun triage_gold_eval -- --nocapture
```

The CI `rust` job runs `cargo test`, so this assertion ships with the default pipeline. The test fails if clustering regressions split or merge `cluster_key` buckets; it prints metric lines with `--nocapture`.

False-quarantine rate: share of human `product_bug` items whose prediction is `flaky`. The gold eval asserts `false_quarantine_rate ≤ 0.25` so CI blocks shipping if the fixture regresses above that bar for the opt-in quarantine policy.

## Benchmark a live model

Opt-in / ignored by default. Runs the real labeling adapter (`chat_json` + `LABEL_SYSTEM` + validate-with-retry) against every gold item. Prints accuracy (overall and per class), false-quarantine rate, invalid-JSON rate, and latency p50/p95.

```bash
SUITRUN_AI_MODEL=<ollama-or-openai-model-id> cargo test -p suitrun triage_gold_eval_live -- --ignored --nocapture
```

Optional: `SUITRUN_AI_BASE_URL` (default `http://127.0.0.1:11434/v1`), `SUITRUN_AI_TIMEOUT_SECS`, `SUITRUN_AI_API_KEY`. Default `cargo test` stays offline; this test is `#[ignore]`d unless you pass `--ignored` and set `SUITRUN_AI_MODEL`.

## Live results (this repo)

Host: CPU-only VM (~15 GiB RAM, no GPU). The issue’s suggested pair (`gpt-oss:20b`, `qwen3-coder:30b`) does not fit here, so the run used smaller Ollama models that load in memory. Gold set size: **n=28**. Numbers are measured from `triage_gold_eval_live` (not estimates).

| Model | accuracy | false_quarantine | invalid_json | p50 ms | p95 ms | per-class (PB / AI / Env / Flaky) |
|-------|----------|------------------|--------------|--------|--------|-----------------------------------|
| `llama3.2:3b` | 0.321 | 0.000 | 0.286 | 6213 | 12574 | 0.75 / 0.00 / 0.375 / 0.00 |
| `qwen2.5:3b` | 0.000 | 0.000 | 1.000 | 7803 | 14291 | 0.00 / 0.00 / 0.00 / 0.00 |
| `qwen2.5:7b` | 0.179 | 0.000 | 0.821 | 17904 | 34483 | 0.25 / 0.333 / 0.125 / 0.00 |

`qwen2.5:3b` almost always put a `suggested_action` value into `label` (decode failure). `qwen2.5:7b` often omitted `evidence` or paraphrased quotes. `llama3.2:3b` was the only model with usable schema compliance on this host.

**Recommended default (small / CPU hosts):** `llama3.2:3b` — best accuracy and lowest invalid-JSON rate among models that fit this VM. **Large-host default** stays `gpt-oss:20b` ([local-ai.md](local-ai.md)) until that model (and `qwen3-coder:30b`) can be re-run on the same gold command with GPU memory.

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
