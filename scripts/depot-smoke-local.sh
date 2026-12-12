#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${COALESCE_BIN:-$ROOT/target/release/coalesce}"
REF="${DEPOT_SMOKE_GIT_REF:-refs/heads/main}"

if [[ ! -x "$BIN" ]]; then
  cargo build --release -p coalesce-runner -C "$ROOT"
fi

CFG="$("$ROOT/scripts/ensure-depot-config.sh")"
exec "$BIN" depot-smoke \
  --depot-config "$CFG" \
  --git-ref "$REF" \
  --timeout-secs "${DEPOT_SMOKE_TIMEOUT:-900}"