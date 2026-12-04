# Backup and restore

Suitrun stores durable state in Postgres and attachment blobs on disk (or S3-compatible storage in later releases).

## Backup

1. Stop writers or accept a brief consistency window.
2. Dump the database:

```bash
pg_dump --format=custom --file=suitrun.dump "$DATABASE_URL"
```

3. Archive attachments:

```bash
tar -czf attachments.tgz -C "$SUITRUN_ATTACHMENT_DIR" .
```

4. Record the Suitrun version (`suitrun --version` or image tag) with the backup.

## Restore

1. Provision an empty Postgres database.
2. Restore:

```bash
pg_restore --clean --if-exists --dbname="$DATABASE_URL" suitrun.dump
```

3. Extract attachments into `SUITRUN_ATTACHMENT_DIR`.
4. Run `suitrun migrate` (no-op if already at tip).
5. Start `suitrun serve` and verify login + a sample run.

## Upgrades

1. Backup first.
2. Pull the new image / binary.
3. Run `suitrun migrate`.
4. Start the new server.
5. Smoke-test auth, repository open, and result entry.
