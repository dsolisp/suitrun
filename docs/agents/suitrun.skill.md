---
name: suitrun
description: Triage Suitrun runs, find flaky clusters, and recommend cases for a diff via MCP.
---

# Suitrun MCP

Connect with a bearer token that includes the scopes you need (`cases.read` minimum; add `results.write` / `cases.write` for ingest and drafts). Endpoint: `POST {SUITRUN_URL}/api/v1/mcp`.

## Why did this run fail?

```
get_run → triage_run → (optional) similar_failures → draft suggests only
```

Use `triage_run` for the run plus its clusters (effective label, evidence, flake stats). Propose labels/defects/quarantine only as drafts (`suggest_cluster_*`); a person approves in the UI/API.

## What is flaky in this project?

```
flaky_tests(project_id)
```

Report flaky-candidate clusters. Quarantine is a suggestion only (`suggest_cluster_quarantine`).

## Which tests should I run for this diff?

```
recommend_cases_for_diff(project_id, changed_files, run_id?)
```

Return the ranked cases and reason codes from the tool. Do not invent extra tests.
