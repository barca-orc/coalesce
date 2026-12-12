#!/usr/bin/env bash
# Resolve coalesce Depot API config for the `coalesce` binary.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/config/coalesce.depot.json"

if [[ -f "$OUT" ]]; then
  echo "$OUT"
  exit 0
fi

PID="${DEPOT_PROJECT_ID:-}"
if [[ -z "$PID" ]] && command -v depot >/dev/null; then
  if [[ -z "${DEPOT_ORG_ID:-}" ]]; then
    echo "Set DEPOT_ORG_ID to barca's Depot org before auto-picking a project (see docs/depot-barca-org.md)" >&2
  else
    PID="$(depot projects list 2>/dev/null | awk -F, 'NR>1 && $2 ~ /coalesce/ { gsub(/^ +| +$/,"",$1); print $1; exit }')"
  fi
fi

if [[ -z "$PID" ]]; then
  echo "Missing $OUT — run depot projects list or set DEPOT_PROJECT_ID" >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT")"
cat >"$OUT" <<EOF
{
  "project_id": "${PID}",
  "owner": "barca-orc",
  "repo": "coalesce",
  "workflow_path": "pr-checks.yml"
}
EOF
echo "$OUT"