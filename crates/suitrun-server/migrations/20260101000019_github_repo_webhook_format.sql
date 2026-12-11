-- Per-project GitHub repo (owner/name) for one-click issue creation from clusters.
ALTER TABLE projects
    ADD COLUMN github_repo TEXT NOT NULL DEFAULT '';

-- Webhook delivery body shape: raw JSON envelope (default), Slack, or Discord.
ALTER TABLE webhooks
    ADD COLUMN format TEXT NOT NULL DEFAULT 'json';

ALTER TABLE webhooks
    ADD CONSTRAINT webhooks_format_check
    CHECK (format IN ('json', 'slack', 'discord'));
