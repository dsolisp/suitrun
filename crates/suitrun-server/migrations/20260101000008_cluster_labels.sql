-- LLM cluster labels + signature cache (issue #8).
-- Model suggestions never change result status. Human rows win over model rows.

CREATE TABLE cluster_labels (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    cluster_id UUID NOT NULL REFERENCES result_clusters(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    label TEXT NOT NULL,
    confidence DOUBLE PRECISION,
    evidence JSONB NOT NULL DEFAULT '[]'::jsonb,
    rationale TEXT NOT NULL DEFAULT '',
    suggested_action TEXT,
    model TEXT,
    raw_response JSONB,
    shadow BOOLEAN NOT NULL DEFAULT FALSE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT cluster_labels_source_chk CHECK (source IN ('model', 'human')),
    CONSTRAINT cluster_labels_label_chk CHECK (
        label IN ('product_bug', 'automation_issue', 'environment', 'flaky')
    ),
    CONSTRAINT cluster_labels_confidence_chk CHECK (
        confidence IS NULL OR (confidence >= 0 AND confidence <= 1)
    ),
    CONSTRAINT cluster_labels_action_chk CHECK (
        suggested_action IS NULL OR suggested_action IN (
            'file_defect', 'fix_test', 'check_environment', 'investigate_flake', 'none'
        )
    )
);

COMMENT ON TABLE cluster_labels IS
    'Suggested or human-overridden failure labels. Never auto-hides results or files defects.';
COMMENT ON COLUMN cluster_labels.shadow IS
    'When true, the model row is stored for evaluation but is not the default UI label.';
COMMENT ON COLUMN cluster_labels.evidence IS
    'JSON array of short quotes copied from the provided failure text.';

CREATE INDEX cluster_labels_cluster_created_idx
    ON cluster_labels (cluster_id, created_at DESC);

CREATE TABLE label_cache (
    signature TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    response JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (signature, model, prompt_version)
);

COMMENT ON TABLE label_cache IS
    'Parsed model label JSON keyed by error signature + model + prompt version.';
