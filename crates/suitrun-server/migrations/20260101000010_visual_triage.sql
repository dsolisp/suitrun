-- Visual diff + VLM assist (issue #14).
-- Convention: result_artifacts.kind baseline | actual (screenshots). Never changes result status.

ALTER TABLE result_artifacts DROP CONSTRAINT result_artifacts_kind_chk;
ALTER TABLE result_artifacts ADD CONSTRAINT result_artifacts_kind_chk CHECK (
    kind IN ('screenshot', 'trace', 'video', 'log', 'other', 'baseline', 'actual')
);

CREATE TABLE result_visual_triage (
    result_id UUID PRIMARY KEY REFERENCES results(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    diff_ratio DOUBLE PRECISION NOT NULL DEFAULT 0,
    model_verdict TEXT,
    model_rationale TEXT NOT NULL DEFAULT '',
    model TEXT,
    override_verdict TEXT,
    override_rationale TEXT NOT NULL DEFAULT '',
    overridden_by UUID REFERENCES users(id) ON DELETE SET NULL,
    overridden_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT result_visual_model_verdict_chk CHECK (
        model_verdict IS NULL
        OR model_verdict IN ('no_change', 'regression', 'noise')
    ),
    CONSTRAINT result_visual_override_verdict_chk CHECK (
        override_verdict IS NULL
        OR override_verdict IN ('no_change', 'regression', 'noise')
    )
);

COMMENT ON TABLE result_visual_triage IS
    'Pixel-diff ratio plus optional VLM/human visual verdict. Never auto-pass/fail.';
