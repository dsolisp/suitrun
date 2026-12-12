-- Skip permanently-failing case embeds during backfill until content changes (#111 R2).
ALTER TABLE cases
    ADD COLUMN embedding_failed_at TIMESTAMPTZ;

COMMENT ON COLUMN cases.embedding_failed_at IS
    'Set when an embed attempt fails; cleared on success or title/summary change. '
    'Backfill skips rows with a non-NULL value so one bad case cannot stall the cursor.';
