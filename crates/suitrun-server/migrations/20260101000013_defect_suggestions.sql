-- Agent/MCP draft defect proposals (issue #65).
-- Distinct from result_defects, which is the approved link a person records.

CREATE TABLE cluster_defect_suggestions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES result_clusters(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX cluster_defect_suggestions_cluster_idx
    ON cluster_defect_suggestions (cluster_id, created_at DESC);

COMMENT ON TABLE cluster_defect_suggestions IS
    'Draft defect URL proposals (e.g. MCP). Never auto-creates result_defects.';
