-- Visual diff + VLM assist (issue #14).
-- Convention: result_artifacts.kind baseline | actual. Never changes result status.

CREATE TYPE visual_verdict AS ENUM ('no_change', 'regression', 'noise');

ALTER TABLE result_artifacts DROP CONSTRAINT result_artifacts_kind_chk;
ALTER TABLE result_artifacts ADD CONSTRAINT result_artifacts_kind_chk CHECK (
    kind IN ('screenshot', 'trace', 'video', 'log', 'other', 'baseline', 'actual')
);

CREATE TABLE result_visual_triage (
    result_id UUID PRIMARY KEY REFERENCES results(id) ON DELETE CASCADE,
    diff_ratio DOUBLE PRECISION NOT NULL DEFAULT 0,
    model_verdict visual_verdict,
    model_rationale TEXT NOT NULL DEFAULT '',
    model TEXT,
    override_verdict visual_verdict,
    override_rationale TEXT NOT NULL DEFAULT '',
    overridden_by UUID REFERENCES users(id) ON DELETE SET NULL,
    overridden_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

COMMENT ON TABLE result_visual_triage IS
    'Pixel-diff ratio plus optional VLM/human visual verdict. Never auto-pass/fail.';
