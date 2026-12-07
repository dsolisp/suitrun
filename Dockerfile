# syntax=docker/dockerfile:1

FROM node:22-alpine AS web
WORKDIR /web
COPY apps/web/package.json apps/web/package-lock.json* ./
RUN npm install
COPY apps/web/ ./
RUN npm run build

FROM rust:1.85-bookworm AS builder
# aws-lc-rs (rustls crypto provider) needs cmake + a C toolchain at build time.
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang \
  && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
RUN cargo build --release -p suitrun -p suitrun-cli

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 \
  && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /src/target/release/suitrun /usr/local/bin/suitrun
COPY --from=builder /src/target/release/suitrun-cli /usr/local/bin/suitrun-cli
COPY --from=web /web/dist /app/web
RUN mkdir -p /data/attachments
ENV SUITRUN_WEB_DIST=/app/web
ENV SUITRUN_ATTACHMENT_DIR=/data/attachments
EXPOSE 8080
CMD ["suitrun", "serve"]
