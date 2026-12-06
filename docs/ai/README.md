# Suitrun AI roadmap

Index for the AI work on Suitrun. Clustering, labeling, Triage UI, MCP (2026-07-28 Streamable HTTP), and real `ai/draft-case` are shipped. Spec-to-test with Playwright agents is documented (no `suitrun gen` CLI); see [`../ai-and-mcp.md`](../ai-and-mcp.md).

| Doc | What it is |
|-----|------------|
| [`triage-mvp-spec.md`](triage-mvp-spec.md) | Design spec for the first release: local-first failure triage plus a real stateless MCP server |
| [`../triage-evaluation.md`](../triage-evaluation.md) | Gold-set format, eval command, shadow mode |
| [`../ai-and-mcp.md`](../ai-and-mcp.md) | Adapter env, draft-case, MCP tools, Playwright spec-to-test path |
| [`../pr-test-selection.md`](../pr-test-selection.md) | Shadow-mode PR recommend (CLI / REST / MCP), recall metric |

## Phases

Work is tracked in GitHub issues under one epic, labeled by phase (GitHub milestones were not available when this was filed):

| Label | Scope |
|-------|-------|
| `phase-1: data` | Richer results + artifacts, CLI ingest, API integration tests, real job worker, queue locking fix |
| `phase-2: triage` | Clustering + flake rate, LLM labeling, Triage UI, evaluation + shadow mode |
| `phase-3: mcp` | Spec-compliant stateless MCP server (2026-07-28) |
| `later` | Spec-to-test with Playwright agents; PR test selection and visual + VLM triage are shipped |

## Principles (short form)

1. Evidence is always shown next to any AI label.
2. Humans can override every label; overrides are audited.
3. A "flaky" label never hides, skips, or auto-quarantines a failure.
4. The model is swappable (OpenAI-compatible endpoint); local Ollama is the default.
5. Local-first: nothing requires a cloud model.
6. AI writes are drafts until a person approves them.
