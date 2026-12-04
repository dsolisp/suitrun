#!/usr/bin/env bash
# Run from your own terminal after: gh auth login -h github.com -p https -w
set -euo pipefail
cd "$(dirname "$0")/.."

gh auth status
OWNER="$(gh api user -q .login)"
REPO="${OWNER}/suitrun"

if ! git rev-parse HEAD >/dev/null 2>&1; then
  git add -A
  git commit -m "$(cat <<'EOF'
Initial public release of Suitrun.

API-first TMS with scoped CI tokens, OpenAPI, JUnit ingest, and operator UI.
EOF
)"
fi

if gh repo view "$REPO" >/dev/null 2>&1; then
  echo "Repo exists: https://github.com/${REPO}"
else
  gh repo create "$REPO" --public --source=. --remote=origin \
    --description "Open-source test management. Run-first execution, versioned cases, CI result ingest."
fi

git push -u origin HEAD:main
gh repo edit "$REPO" --homepage "" 2>/dev/null || true
echo "Published: https://github.com/${REPO}"
