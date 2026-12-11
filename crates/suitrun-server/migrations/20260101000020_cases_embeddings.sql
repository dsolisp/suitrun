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
