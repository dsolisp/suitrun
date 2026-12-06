-- Failure clusters and flake stats (issue #7).
-- Filled by the triage job. Unique (run_id, signature) keeps re-runs idempotent.

CREATE TABLE result_clusters (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id UUID NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    signature TEXT NOT NULL,
    size INT NOT NULL DEFAULT 0,
    representative_result_id UUID REFERENCES results(id) ON DELETE SET NULL,
    representative_text TEXT NOT NULL DEFAULT '',
    flake_stats JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT result_clusters_size_chk CHECK (size >= 0),
    CONSTRAINT result_clusters_run_signature_uid UNIQUE (run_id, signature)
);

COMMENT ON TABLE result_clusters IS
    'Deterministic failure groups for one run, keyed by normalized error_signature.';
COMMENT ON COLUMN result_clusters.flake_stats IS
    'Data-only flake summary for the cluster. Never changes result status or CI gates.';
COMMENT ON COLUMN result_clusters.representative_text IS
    'Original (un-normalized) failure snippet for display.';

CREATE INDEX result_clusters_run_idx ON result_clusters (run_id);
CREATE INDEX result_clusters_project_idx ON result_clusters (project_id, created_at DESC);
CREATE INDEX result_clusters_signature_idx ON result_clusters (signature);

CREATE TABLE result_cluster_members (
    cluster_id UUID NOT NULL REFERENCES result_clusters(id) ON DELETE CASCADE,
    result_id UUID NOT NULL REFERENCES results(id) ON DELETE CASCADE,
    PRIMARY KEY (cluster_id, result_id),
    CONSTRAINT result_cluster_members_result_uid UNIQUE (result_id)
);

COMMENT ON TABLE result_cluster_members IS
    'Membership of a result in exactly one cluster for its run.';

CREATE INDEX result_cluster_members_result_idx ON result_cluster_members (result_id);
