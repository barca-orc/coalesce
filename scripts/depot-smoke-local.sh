#!/usr/bin/env bash
# Smoke-test Depot CI using the Depot CLI (uses `depot login`, not DEPOT_TOKEN).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="${DEPOT_CI_REPO:-barca-orc/coalesce}"
WF="${DEPOT_CI_WORKFLOW:-.depot/workflows/pr-checks.yml}"
ORG_ARGS=()
if [[ -n "${DEPOT_ORG_ID:-}" ]]; then
  ORG_ARGS=(--org "$DEPOT_ORG_ID")
else
  echo "Tip: export DEPOT_ORG_ID to barca's Depot org (not sciemo). See docs/depot-barca-org.md" >&2
fi

cd "$ROOT"
echo "Depot CI run: repo=$REPO workflow=$WF"
exec depot ci run --workflow "$WF" --repo "$REPO" "${ORG_ARGS[@]}" "$@"