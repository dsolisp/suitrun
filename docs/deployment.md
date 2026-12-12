# Production deployment

Suitrun listens on plain HTTP. Put [Caddy](https://caddyserver.com/) in front for automatic HTTPS. This guide uses the repo’s `docker compose` stack plus one override that adds Caddy and production secrets.

## Quick start

Requires [Docker Compose](https://docs.docker.com/compose/) **v2.24.4 or later** (`ports: !override []` in the prod file).

1. Point a DNS A/AAAA record for your hostname at the host (needed for ACME).
2. Export secrets (do not commit them):

```bash
export SUITRUN_DOMAIN=suitrun.example
export SUITRUN_PUBLIC_URL=https://suitrun.example
export SUITRUN_ADMIN_PASSWORD='choose-a-long-password'
export POSTGRES_PASSWORD='choose-a-db-password'
```

3. Pull the published multi-arch image and start (no Rust toolchain on the host):

```bash
# Optional pin; omit to use :latest (stable tags only — prereleases do not move :latest)
export SUITRUN_VERSION=0.1.0

docker compose -f docker-compose.yml -f docker-compose.prod.yml pull
docker compose -f docker-compose.yml -f docker-compose.prod.yml up -d
```

Image: `ghcr.io/dsolisp/suitrun:${SUITRUN_VERSION:-latest}` (built from the repo `Dockerfile` on each `v*` tag). New GHCR packages start **private** until you set visibility to Public under the repo’s Packages settings. Local `docker compose up` still builds from source via `docker-compose.override.yml`.

Upgrade:

```bash
export SUITRUN_VERSION=0.2.0   # or leave unset for :latest
docker compose -f docker-compose.yml -f docker-compose.prod.yml pull
docker compose -f docker-compose.yml -f docker-compose.prod.yml up -d
```

4. Open `https://$SUITRUN_DOMAIN` and sign in with `SUITRUN_ADMIN_EMAIL` (default `admin@suitrun.local`) and your admin password.

The override keeps `db`, `app`, and `worker` from `docker-compose.yml`, stops publishing Postgres/`app` ports on the host, and adds Caddy on 80/443. The **worker** service must stay running: closing a run enqueues triage jobs that only the worker claims. About once an hour the worker also runs purge directly (not a job): expired sessions, idempotency keys older than 24h, `done` and `failed` jobs older than 24h, `delivered` and `failed` webhook deliveries of the same age, and attachment/`result_artifacts` files with no DB row. Orphan file deletes skip paths newer than a fixed **1-hour grace window** so in-flight uploads are not removed.

If an older image ran as root and `suitrun_attachments` is still root-owned, fix once: `docker compose run --rm --user root --entrypoint chown app -R suitrun:suitrun /data/attachments`.

Migration `20260101000016` adds a unique index on `lower(email)`. If startup fails with `users has case-duplicate emails`, find them with `SELECT lower(email), count(*) FROM users GROUP BY 1 HAVING count(*) > 1`, merge or rename the extras, then restart.

`POSTGRES_PASSWORD` only applies when Postgres initializes an empty data volume. If you already ran the dev stack, `suitrun_pg` still has password `suitrun`—start with a fresh volume, or run `ALTER USER suitrun PASSWORD '…';` before switching.

Compose uses `pgvector/pgvector:0.8.7-pg16` (Debian/glibc). Older local stacks used `postgres:16-alpine` (musl). Reusing an existing `suitrun_pg` volume across that switch can leave text indexes with the wrong collation. After the first start on the new image, run `REINDEX DATABASE suitrun;` once, or recreate the volume.

Backups: [`backup-restore.md`](backup-restore.md).

## Required settings

Verified against `crates/suitrun-server/src/config.rs`:

| Variable | Production requirement |
|----------|------------------------|
| `SUITRUN_ENV` | Not `dev` / `test`. The override sets `production`. Outside `dev`/`test`, `suitrun serve` refuses a default or short admin password. |
| `SUITRUN_ADMIN_PASSWORD` | Non-default, at least 12 characters (not `adminadmin`). |
| `SUITRUN_PUBLIC_URL` | Public `https://…` base URL (no trailing slash). Required for OIDC callbacks; set it to the same origin users and CI reach. |
| `POSTGRES_PASSWORD` | Replaces the compose default `suitrun` password on first init; wired into `DATABASE_URL` for `app` and `worker`. |
| `SUITRUN_DOMAIN` | Hostname Caddy uses for ACME certificates (usually the host part of `SUITRUN_PUBLIC_URL`). |

Optional OIDC: [`saml-oidc.md`](saml-oidc.md). CI reporting: [`ci-integration.md`](ci-integration.md).

## Post-quantum TLS (Caddy)

Caddy **2.10 or later** (the `caddy:2` image) enables the hybrid group `X25519MLKEM768` by default for TLS 1.3 client connections. That comes from Go 1.24 `crypto/tls`; Caddy’s default curve list is `X25519MLKEM768`, `X25519`, and `P-256` ([Caddy v2.10.0 release notes](https://github.com/caddyserver/caddy/releases/tag/v2.10.0), [`defaultCurves` in caddytls](https://github.com/caddyserver/caddy/blob/v2.10.0/modules/caddytls/values.go)).

`docker-compose.prod.yml` uses `caddy:2`. Leave the Caddyfile `curves` option unset. Setting `curves` without `x25519mlkem768` replaces the defaults and turns the hybrid group off.

### Confirm the negotiated group

With OpenSSL 3.5+ (or another client that offers the hybrid group):

```bash
openssl s_client -connect "$SUITRUN_DOMAIN:443" -servername "$SUITRUN_DOMAIN" \
  -groups X25519MLKEM768 -tls1_3 </dev/null 2>/dev/null | grep -i group
```

Expect a line naming `X25519MLKEM768`. Chromium’s security panel for the site also shows the key exchange when the browser negotiated the hybrid group.

Clients that do not offer `X25519MLKEM768` still fall back to classical `X25519` or `P-256`.

## Security notes

**Quantum-resistant in Suitrun itself (algorithm choice, not a formal PQ claim):**

- Passwords: Argon2 (`auth.rs`).
- Session and API token storage: SHA-256 hashes of random tokens (`hash_token`). Raw API token secrets are shown once at creation.
- Webhook delivery signatures: HMAC-SHA256 (`webhooks.rs`).

**Depends on how you deploy:**

- Browser and CI TLS terminate at the reverse proxy. With Caddy 2.10 or later as above, hybrid post-quantum key exchange is available by default.
- OIDC ID tokens are signed by the IdP (typically RSA or ECDSA). Suitrun verifies them via JWKS; the strength of those signatures is the IdP’s choice.

**Outbound HTTPS** from the Suitrun server and CLI uses rustls with the **aws-lc-rs** provider and prefers hybrid `X25519MLKEM768` (see issue [#68](https://github.com/dsolisp/suitrun/issues/68)). Peers that do not offer the hybrid still fall back to classical groups.
