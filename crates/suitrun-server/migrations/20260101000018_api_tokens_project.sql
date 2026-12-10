-- Project-scoped API tokens (#85): nullable bind; NULL keeps global tokens.

ALTER TABLE api_tokens
    ADD COLUMN project_id UUID REFERENCES projects(id) ON DELETE CASCADE;

CREATE INDEX api_tokens_project_id_idx ON api_tokens (project_id)
    WHERE project_id IS NOT NULL;
