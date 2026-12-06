-- Defects and quarantine suggestions for triage UI (issue #9).
-- One defect per cluster. Quarantine is a recorded recommendation only.

CREATE TABLE result_defects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES result_clusters(id) ON DELETE CASCADE,
    result_id UUID NOT NULL REFERENCES results(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tracker TEXT NOT NULL DEFAULT 'url',
    external_id TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (cluster_id)
);

COMMENT ON TABLE result_defects IS
    'One approved defect link per failure cluster. Never auto-created by the model.';

CREATE TABLE cluster_quarantine_suggestions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES result_clusters(id) ON DELETE CASCADE,
    reason TEXT NOT NULL DEFAULT '',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX cluster_quarantine_cluster_idx
    ON cluster_quarantine_suggestions (cluster_id, created_at DESC);

COMMENT ON TABLE cluster_quarantine_suggestions IS
    'Human-approved quarantine recommendations. Never skip or change result status.';
