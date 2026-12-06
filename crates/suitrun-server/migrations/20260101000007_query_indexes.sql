-- Indexes for list/pagination, search, and FK lookups used by current handlers.
-- Skips columns already covered by PKs/UNIQUE/earlier migrations, and FKs with
-- no matching filter (assignee_id, runs.plan_id/milestone_id, attachments.project_id).
-- job_queue_pending_idx already covers FOR UPDATE SKIP LOCKED claim.

-- plans: list_plans WHERE project_id ORDER BY created_at DESC
CREATE INDEX plans_project_created_idx ON plans (project_id, created_at DESC);

-- milestones: list_milestones WHERE project_id
CREATE INDEX milestones_project_idx ON milestones (project_id);

-- shared_steps: list_shared_steps WHERE project_id ORDER BY name
CREATE INDEX shared_steps_project_name_idx ON shared_steps (project_id, name);

-- webhooks: list_webhooks / dispatch WHERE project_id ORDER BY created_at DESC
CREATE INDEX webhooks_project_created_idx ON webhooks (project_id, created_at DESC);

-- api_tokens: list_api_tokens WHERE user_id ORDER BY created_at DESC
CREATE INDEX api_tokens_user_id_idx ON api_tokens (user_id);

-- tests: list_tests WHERE run_id ORDER BY position (existing run_id indexes omit position)
CREATE INDEX tests_run_position_idx ON tests (run_id, position);

-- tests: case delete CASCADE + triage flake history WHERE case_id
CREATE INDEX tests_case_id_idx ON tests (case_id);

-- requirement_cases: case delete CASCADE (PK is (requirement_id, case_id) only)
CREATE INDEX requirement_cases_case_id_idx ON requirement_cases (case_id);

-- search: ILIKE '%q%' cannot use cases_title_fts_idx; pg_trgm GIN can
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX cases_title_trgm_idx ON cases USING gin (title gin_trgm_ops);
CREATE INDEX cases_external_key_trgm_idx ON cases USING gin (external_key gin_trgm_ops);
