#!/usr/bin/env bash
# Shared image smoke checks for CI and the GHCR release job.
# Verifies: non-root UID, writable attachments dir, `suitrun --help`,
# and `suitrun migrate --help` (CLI help only — does not run a DB migration).
# Usage: scripts/docker-smoke.sh <image>
set -euo pipefail

IMAGE="${1:?usage: docker-smoke.sh <image>}"

user=$(docker run --rm --entrypoint id "$IMAGE" -u)
test "$user" != "0"

docker run --rm --entrypoint test "$IMAGE" -w /data/attachments
docker run --rm --entrypoint suitrun "$IMAGE" --help >/dev/null
docker run --rm --entrypoint suitrun "$IMAGE" migrate --help >/dev/null
