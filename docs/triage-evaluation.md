# Triage evaluation (gold set + shadow mode)

Measure clustering and label quality against human-labeled failures before trusting model output.

## Gold set format

Small synthetic example under [`testdata/triage-gold/`](../testdata/triage-gold/) as JSONL (one object per line). No secrets or customer PII.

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

## Run the eval

Pure Rust metrics (cluster purity, signature collision rate, label accuracy overall/per-class, false-quarantine rate). No GPU, no network:

```bash
cargo test -p suitrun triage_gold_eval -- --nocapture
```

The CI `rust` job runs `cargo test`, so this assertion ships with the default pipeline. The test fails if clustering regressions split or merge `cluster_key` buckets; it prints metric lines with `--nocapture`.

False-quarantine rate: share of human `product_bug` items whose `mock_label` is `flaky`. Enabling a project's quarantine policy (`PUT /projects/{id}` with `quarantine_policy_enabled: true`) is refused when this gold rate exceeds `0.25` (`eval::FALSE_QUARANTINE_POLICY_MAX`).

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
