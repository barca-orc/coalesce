#!/usr/bin/env bash
# Write config/coalesce.depot.json from DEPOT_PROJECT_ID (gitignored).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/config/coalesce.depot.json"
PID="${DEPOT_PROJECT_ID:-}"

if [[ -f "$OUT" ]]; then
  echo "$OUT"
  exit 0
fi

if [[ -z "$PID" ]]; then
  echo "Set DEPOT_PROJECT_ID or create $OUT from config/coalesce.depot.json.example" >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT")"
cat >"$OUT" <<EOF
{
  "project_id": "${PID}",
  "owner": "barca-orc",
  "repo": "coalesce",
  "workflow_path": ".depot/workflows/pr-checks.yml"
}
EOF
echo "$OUT"