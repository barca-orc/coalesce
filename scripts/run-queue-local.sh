#!/usr/bin/env bash
# Run one coalesce queue tick locally (no GitHub Actions workflow scope needed).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="${1:-dry_run}"
STATE="${COALESCE_STATE_DIR:-$ROOT/.coalesce}"
BIN="${COALESCE_BIN:-$ROOT/target/release/coalesce}"

if [[ ! -x "$BIN" ]]; then
  cargo build --release -p coalesce-runner -C "$ROOT"
fi

case "$MODE" in
  live) ARGS=(--no-dry-run) ;;
  shadow) ARGS=(--no-dry-run --shadow) ;;
  shadow_simulate) ARGS=(--no-dry-run --shadow-simulate) ;;
  *) ARGS=(--dry-run) ;;
esac

DEPOT_ARGS=()
if [[ -n "${DEPOT_PROJECT_ID:-}" ]] || [[ -f "$ROOT/config/coalesce.depot.json" ]]; then
  CFG="$("$ROOT/scripts/ensure-depot-config.sh")"
  DEPOT_ARGS=(--depot-config "$CFG")
fi

mkdir -p "$STATE"
exec "$BIN" run \
  --state-dir "$STATE" \
  --github-config "$ROOT/config/coalesce.github.json" \
  "${DEPOT_ARGS[@]}" \
  --failure-workspace "$ROOT" \
  --budget-secs "${COALESCE_BUDGET_SECS:-120}" \
  --poll-interval-secs 30 \
  "${ARGS[@]}"