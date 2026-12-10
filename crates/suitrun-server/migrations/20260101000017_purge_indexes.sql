-- Indexes for hourly purge (issue #84). Safe on existing rows (non-unique).
CREATE INDEX IF NOT EXISTS sessions_expires_at_idx ON sessions (expires_at);
CREATE INDEX IF NOT EXISTS job_queue_status_created_idx ON job_queue (status, created_at);
CREATE INDEX IF NOT EXISTS webhook_deliveries_status_updated_idx
    ON webhook_deliveries (status, updated_at);
