#!/usr/bin/env bash
# Recreate a Depot *build* project named coalesce (new id). Does not restore deleted projects.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ORG="${DEPOT_ORG_ID:?Set DEPOT_ORG_ID to barca's Depot organization id (not sciemo unless intentional)}"
NAME="${DEPOT_PROJECT_NAME:-coalesce}"

echo "Creating Depot project '$NAME' in org $ORG ..."
JSON="$(depot projects create "$NAME" --organization "$ORG")"
echo "$JSON"
PID="$(echo "$JSON" | sed -n 's/.*"project_id":"\([^"]*\)".*/\1/p')"
if [[ -z "$PID" ]]; then
  echo "Could not parse project_id from output; set DEPOT_PROJECT_ID manually" >&2
  exit 1
fi
export DEPOT_PROJECT_ID="$PID"
"$ROOT/scripts/ensure-depot-config.sh"
echo ""
echo "Next: In Depot dashboard (org $ORG), link GitHub repo barca-orc/coalesce to this project for Depot CI."
echo "Then: export DEPOT_ORG_ID=$ORG && ./scripts/depot-smoke-local.sh"