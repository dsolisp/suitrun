# Suitrun agent standards

Owner rules for humans and AI coding agents. Follow these on every change. No cleanup PR later.

## Non-negotiables

- SOLID, YAGNI, DRY, and clean code from the first commit. A PR that needs a later cleanup pass is a rejected PR.
- Ship the smallest diff that fully solves the issue.
- Prefer well-known crates and npm packages over hand-rolled code.
- No speculative abstractions: no single-implementation traits, unused config knobs, or "future" hooks.
- No duplication between the server, the CLI, and the web app. Share types and clients; do not copy models.
- Delete dead code. Do not comment it out.

## Repo map

| Path | What |
|------|------|
| `crates/suitrun-server` | HTTP API (`suitrun` package): axum, sqlx, Postgres 16, utoipa OpenAPI, jobs, triage |
| `crates/suitrun-cli` | CLI: auth tokens, JUnit/Playwright ingest, artifact upload |
| `apps/web` | Operator SPA: Vite, React 19, TypeScript, TanStack Router/Query |
| `packages/api-client` | Generated TypeScript fetch client from `openapi/openapi.json` |
| `packages/playwright-reporter` | Live Playwright reporter (`@suitrun/playwright-reporter`) |
| `crates/suitrun-server/migrations` | sqlx SQL migrations (applied by `suitrun migrate` / CI) |
| `openapi/` | Committed OpenAPI spec; CI fails on drift |

## Commands

From `.github/workflows/ci.yml` and `README.md`. Do not invent others.

```bash
# Rust (needs DATABASE_URL for Postgres tests; CI uses pgvector/pgvector:0.8.7-pg16)
export DATABASE_URL=postgres://suitrun:suitrun@127.0.0.1:5432/suitrun
cargo build -p suitrun -p suitrun-cli
cargo test -p suitrun -p suitrun-cli -- --nocapture
cargo test -p suitrun --test api -- --nocapture   # #[sqlx::test] HTTP contracts
cargo run -p suitrun -- migrate

# OpenAPI + api-client
cargo run -p suitrun -- openapi --out openapi/openapi.json
npm run openapi:generate   # root: regenerates openapi + packages/api-client

# Web (apps/web)
cd apps/web && npm ci || npm install
npm run typecheck
npm run build
npm run lint               # oxlint

# api-client package (packages/api-client)
npm install && npm run generate && npm run typecheck
```

CI jobs that must stay green: `rust`, `web`, `docker`.

## Testing

- Prefer focused, table-driven tests that cover distinct behavior. Drop redundant cases.
- Postgres integration: `#[sqlx::test(migrations = "./migrations")]` in `crates/suitrun-server/tests/api.rs` (needs `DATABASE_URL`).
- Older server tests may use `db_test!` (`test_db.rs`); prefer `#[sqlx::test]` for new HTTP/DB contracts.
- Unit tests for pure parsing/mapping stay in-module (`#[test]` / `#[tokio::test]`).

## Pull requests

- One issue per PR. Put `Closes #N` in the body.
- `main` is protected: work on a branch and open a PR. Do not push to `main`.
- CI green on `rust`, `web`, and `docker` before asking for review.
- PR body states the diff size (files / lines) and what was deliberately deferred. Note deferred work on the tracking issue, not only in chat.

## Pointers

- Operator docs: [`README.md`](README.md) → [`docs/`](docs/).
- Known debt: open refactor/perf/fix issues **#21–#35**. Prefer those over inventing new structure.
