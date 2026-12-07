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
- `GET /api/v1/clusters/{id}` — members, artifacts, defect / quarantine suggestions
- `GET /api/v1/clusters/{id}/similar` — nearest clusters in the project by embedding (suggestions only)

Clusters group failures that share an `error_signature` after stack normalization. Flake stats on each cluster are data only (`is_flaky_candidate`, `consistently_failing`); nothing is skipped or quarantined automatically.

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

## Defect and quarantine suggestions

From the cluster detail panel (or the matching APIs) you can record a defect URL or a quarantine **suggestion**. Suggestions are recommendations only — failing tests stay failed and visible.

## Visual evidence

Baseline/actual screenshots on a result drive a separate `visual_triage` job. See [visual-triage.md](visual-triage.md).

![Triage with cluster open](assets/screenshots/triage.webp)
