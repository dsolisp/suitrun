-- Opt-in CI quarantine policy (issue #67). Off by default; approved entries
-- match (case_id, signature). Suggestions table stays draft-only for MCP.

ALTER TABLE projects
    ADD COLUMN quarantine_policy_enabled BOOLEAN NOT NULL DEFAULT false;

COMMENT ON COLUMN projects.quarantine_policy_enabled IS
    'When true, human-approved result_quarantines may mark matching failures quarantined for CI.';

CREATE TABLE result_quarantines (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    case_id UUID NOT NULL REFERENCES cases(id) ON DELETE CASCADE,
    signature TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    owner_id UUID NOT NULL REFERENCES users(id),
    expires_at TIMESTAMPTZ NOT NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    released_at TIMESTAMPTZ,
    release_reason TEXT
);

CREATE UNIQUE INDEX result_quarantines_active_uniq
    ON result_quarantines (project_id, case_id, signature)
    WHERE released_at IS NULL;

CREATE INDEX result_quarantines_case_idx
    ON result_quarantines (project_id, case_id)
    WHERE released_at IS NULL;

COMMENT ON TABLE result_quarantines IS
    'Human-approved quarantine entries. Applied only when project.quarantine_policy_enabled.';
