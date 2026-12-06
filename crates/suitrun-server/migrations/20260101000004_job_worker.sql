-- Job worker idempotency (issue #6).
-- One active triage job per run. A finished or failed row does not block a later close.
-- Status stays TEXT; the check only records the states the worker uses.

ALTER TABLE job_queue
    ADD COLUMN dedupe_key TEXT;

COMMENT ON COLUMN job_queue.dedupe_key IS
    'Idempotency key for jobs that must not pile up. Triage stores the run id. Unique with kind while the row is pending or running.';

ALTER TABLE job_queue
    ADD CONSTRAINT job_queue_status_chk
    CHECK (status IN ('pending', 'running', 'done', 'failed'));

CREATE UNIQUE INDEX job_queue_active_dedupe_idx
    ON job_queue (kind, dedupe_key)
    WHERE dedupe_key IS NOT NULL
      AND status IN ('pending', 'running');
