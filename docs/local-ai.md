# Local AI setup

Suitrun talks to any OpenAI-compatible chat endpoint. Defaults target [Ollama](https://ollama.com/) on localhost. AI is optional: clustering, flake stats, and the UI work with `SUITRUN_AI_ENABLED` off.

## Models

| Use | Suggested Ollama model | Notes |
|-----|------------------------|-------|
| Cluster labels, AI draft-case | `gpt-oss:20b` | Default `SUITRUN_AI_MODEL` |
| Visual triage (crops) | `qwen2.5vl:7b` (or `qwen3-vl:8b`) | Same `SUITRUN_AI_*` endpoint; vision content parts |

Pull examples:

```bash
ollama pull gpt-oss:20b
ollama pull qwen2.5vl:7b
```

Point Suitrun at Ollama’s OpenAI-compatible base (`/v1`). For visual work, set `SUITRUN_AI_MODEL` to the vision model (or run a second process with that env if you keep text and vision models separate).

## Environment

| Variable | Default | Notes |
|----------|---------|-------|
| `SUITRUN_AI_ENABLED` | `false` | Kill switch |
| `SUITRUN_AI_BASE_URL` | `http://127.0.0.1:11434/v1` | OpenAI-compatible base URL |
| `SUITRUN_AI_MODEL` | `gpt-oss:20b` | Chat / vision model id |
| `SUITRUN_AI_API_KEY` | empty | Optional bearer |
| `SUITRUN_AI_TIMEOUT_SECS` | `60` | Per-request timeout |
| `SUITRUN_TRIAGE_SHADOW` | `false` | Store model labels as `shadow` ([triage-evaluation.md](triage-evaluation.md)) |

Also in [`.env.example`](../.env.example).

## What AI does (and does not)

- Suggests cluster labels with evidence quotes after clustering ([triage.md](triage.md)).
- Drafts case text over `POST /api/v1/ai/draft-case` ([draft-case.md](draft-case.md)).
- Classifies visual crops as `regression` / `noise` when pixel diff finds a change ([visual-triage.md](visual-triage.md)).

The model never changes result status, skips tests, files defects, or quarantines cases. Unreachable / disabled AI leaves clusters unlabeled (`label_status: pending`) and still records pixel-only visual rows.
