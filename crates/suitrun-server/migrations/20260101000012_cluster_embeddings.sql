-- Similar-failure search (issue #64). Requires the pgvector extension
-- (pgvector/pgvector:pg16 image in Compose and CI).

CREATE EXTENSION IF NOT EXISTS vector;

ALTER TABLE result_clusters
    ADD COLUMN embedding vector(768);

COMMENT ON COLUMN result_clusters.embedding IS
    'Optional 768-d embedding of normalized representative failure text. '
    'NULL when AI is off or embedding failed. Dimension matches nomic-embed-text.';

-- Cosine distance; partial index skips clusters that were never embedded.
CREATE INDEX result_clusters_embedding_hnsw_idx
    ON result_clusters
    USING hnsw (embedding vector_cosine_ops)
    WHERE embedding IS NOT NULL;
