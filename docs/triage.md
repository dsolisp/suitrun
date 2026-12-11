# Failure triage

Closing a run enqueues one `triage` job. The worker fingerprints failures, upserts clusters, stores flake stats, and (when AI is on) embeds normalized failure text plus requests LLM labels. Result status is never changed by triage, embeddings, or the model.

## Close a run

```bash
curl -sS -X PUT "$SUITRUN_URL/api/v1/runs/$RUN_ID" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"status":"closed"}'
```

A second close while the job is still `pending` or `running` does not insert another row. The worker process (`suitrun worker`, or the `worker` service in Compose) claims the job.

## Clusters

- `GET /api/v1/runs/{id}/clusters` — list with effective labels and flake stats
- `GET /api/v1/clusters/{id}` — members, artifacts, defect / quarantine (draft + approved)
- `GET /api/v1/clusters/{id}/similar` — nearest clusters in the project by embedding (suggestions only)

Clusters group failures that share an `error_signature` after stack normalization. Flake stats on each cluster are data only (`is_flaky_candidate`, `consistently_failing`). Quarantine never runs automatically from model labels.

### Similar failures (embeddings)

When `SUITRUN_AI_ENABLED` is on, the triage worker calls the OpenAI-compatible embeddings endpoint and stores a 768-d vector on each cluster (`nomic-embed-text` by default; see [local-ai.md](local-ai.md)). `GET /api/v1/clusters/{id}/similar` and the MCP tool `similar_failures` return nearest neighbors by cosine distance. Suggestions never merge clusters or change statuses.

With AI off no embeddings are written and the endpoint sets `disabled: true`. The items list is empty whenever the source cluster has no embedding (the normal AI-off case). The UI hides the similar section when `disabled` or when `items` is empty.

## Labels and override

Labels: `product_bug` | `automation_issue` | `environment` | `flaky`.

`effective_label` prefers the latest human override, else the latest non-shadow model row. Override:

```bash
curl -sS -X POST "$SUITRUN_URL/api/v1/clusters/$CLUSTER_ID/override" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"label":"product_bug","rationale":"API returns 500 on valid login"}'
```

Model and human writes go to `audit_events`. Enable LLM labeling with `SUITRUN_AI_*` ([local-ai.md](local-ai.md)). Shadow mode: [triage-evaluation.md](triage-evaluation.md).

## Defect and quarantine

From the cluster detail panel (or the matching APIs) you can record a defect URL or approve a quarantine entry.

### Create GitHub issue

One-click handoff to GitHub (not a built-in tracker):

1. Set `SUITRUN_GITHUB_TOKEN` on the server (never returned by the API). Off when unset. The API base is fixed to `https://api.github.com` (not env-configurable).
2. Set the project’s `github_repo` to `owner/name` via `PUT /api/v1/projects/{id}` (slug only; rejects `.` / `..` / `.git` / URLs).
3. `POST /api/v1/clusters/{id}/defects/github` (`cases.edit`) creates one GitHub issue (title, fenced failure text, distinct case keys capped at 20, flake stats, Suitrun link with `?cluster=`), then records the returned URL through the same defect path as a manual URL. Concurrent clicks serialize on the cluster row; a second call is **409** and does not call GitHub again.

`GET /api/v1/integrations/github` (authenticated) returns `{ "enabled": true|false }` — never the token.

Outbound GitHub errors map to clear 4xx when possible: **400** for 401/403/404/422 from GitHub (bad token, denied, missing repo, validation); **503** for GitHub 5xx and transport failures. Responses never echo the token.

The cluster UI shows **Create GitHub issue** only when the token is configured and `github_repo` is set.

### Opt-in quarantine policy (CI)

Per-project flag `quarantine_policy_enabled` (default **off**). When off, approved entries are stored but ingest never rewrites status and CLI `strict` stays unmatched/errors-only.

When on:

1. A human creates an approved entry via `POST /api/v1/clusters/{id}/quarantine` with required `expires_at` and `owner_id` (MCP `suggest_cluster_quarantine` remains a non-effective draft).
2. Matching is **case + failure signature**. A new signature on the same test stays `failed`.
3. Ingest may mark matching failures `quarantined` (still clustered and visible in triage/reports).
4. Expired entries do not apply. After `N=3` consecutive passes for the case, active entries auto-release (`triage.quarantine.release` audit).
5. CLI / Action `--strict` fails on unmatched/errors as before, and also when `blocking_failures > 0` (non-quarantined `failed` tests) while the policy is on.

The CI gold eval asserts `false_quarantine_rate ≤ 0.25` (see [triage-evaluation.md](triage-evaluation.md)); that gate lives in the test, not in `PUT /projects`. Model `flaky` labels alone never create or apply quarantine.

## Visual evidence

Baseline/actual screenshots on a result drive a separate `visual_triage` job. See [visual-triage.md](visual-triage.md).

![Triage with cluster open](assets/screenshots/triage.webp)
