-- Semantic case matching for recommend (issue #111). Reuses pgvector from cluster embeddings.

ALTER TABLE cases
    ADD COLUMN embedding vector(768);

COMMENT ON COLUMN cases.embedding IS
    'Optional 768-d embedding of title + external_key (+ latest summary). '
    'NULL when AI is off or embedding failed. Dimension matches nomic-embed-text.';

CREATE INDEX cases_embedding_hnsw_idx
    ON cases
    USING hnsw (embedding vector_cosine_ops)
    WHERE embedding IS NOT NULL;

-- Brief embed outages: skip for 24h, then retry. Cleared on success / content change.
ALTER TABLE cases
    ADD COLUMN embedding_failed_at TIMESTAMPTZ;

COMMENT ON COLUMN cases.embedding_failed_at IS
    'Set when an embed attempt fails; cleared on success or title/summary change. '
    'Backfill skips rows failed within the last 24 hours so a brief outage cannot '
    'blacklist a case forever, and one bad case cannot stall the cursor.';
