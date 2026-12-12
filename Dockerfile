# syntax=docker/dockerfile:1

FROM node:22-alpine AS web
WORKDIR /src
# Workspace install: @suitrun/api-client is private and not on the public registry.
COPY package.json package-lock.json .npmrc ./
COPY apps/web/package.json apps/web/
COPY packages/api-client/package.json packages/api-client/
COPY packages/playwright-reporter/package.json packages/playwright-reporter/
RUN npm ci
COPY apps/web apps/web
COPY packages/api-client packages/api-client
RUN npm run build -w suitrun-web

FROM rust:1.89-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
RUN cargo build --release -p suitrun -p suitrun-cli

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 \
  && rm -rf /var/lib/apt/lists/* \
  && groupadd --system suitrun \
  && useradd --system --gid suitrun --home-dir /app --shell /usr/sbin/nologin suitrun
WORKDIR /app
COPY --from=builder /src/target/release/suitrun /usr/local/bin/suitrun
COPY --from=builder /src/target/release/suitrun-cli /usr/local/bin/suitrun-cli
COPY --from=web /src/apps/web/dist /app/web
RUN mkdir -p /data/attachments && chown -R suitrun:suitrun /data/attachments
ENV SUITRUN_WEB_DIST=/app/web
ENV SUITRUN_ATTACHMENT_DIR=/data/attachments
USER suitrun
EXPOSE 8080
CMD ["suitrun", "serve"]
