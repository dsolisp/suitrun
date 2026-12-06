-- Result evidence for failure triage (issue #3).
-- Forward-only: existing rows keep NULL in the new columns.
-- Clients that send only status, comment, and elapsed_ms stay valid.

ALTER TABLE results
    ADD COLUMN error_signature TEXT,
    ADD COLUMN env TEXT,
    ADD COLUMN commit_sha TEXT,
    ADD COLUMN branch TEXT,
    ADD COLUMN attempt INT,
    ADD COLUMN raw_failure JSONB;

COMMENT ON COLUMN results.error_signature IS
    'Normalized failure fingerprint. Clustering fills this later; ingest may leave it null.';
COMMENT ON COLUMN results.env IS
    'Environment name. A formal environments table is deferred.';
COMMENT ON COLUMN results.commit_sha IS 'Commit under test.';
COMMENT ON COLUMN results.branch IS 'Branch or ref under test.';
COMMENT ON COLUMN results.attempt IS
    'Retry number. Convention is 1 for the first execution; 0 is allowed.';
COMMENT ON COLUMN results.raw_failure IS
    'Original failure payload (type, message, stack, stdout, stderr), distinct from the human comment.';

CREATE INDEX results_error_signature_idx ON results (error_signature)
    WHERE error_signature IS NOT NULL;

-- Per-result files (screenshot, trace, video, log). Case and step files stay in attachments.
CREATE TABLE result_artifacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    result_id UUID NOT NULL REFERENCES results(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    filename TEXT NOT NULL,
    content_type TEXT NOT NULL,
    byte_size BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    storage_key TEXT NOT NULL,
    uploaded_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT result_artifacts_kind_chk CHECK (
        kind IN ('screenshot', 'trace', 'video', 'log', 'other')
    )
);

COMMENT ON TABLE result_artifacts IS
    'Evidence files owned by a result. Bytes live in the attachment directory under storage_key.';

CREATE INDEX result_artifacts_result_idx ON result_artifacts (result_id, created_at DESC);
CREATE INDEX result_artifacts_project_idx ON result_artifacts (project_id);
