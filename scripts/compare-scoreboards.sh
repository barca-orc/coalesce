#!/usr/bin/env bash
# Compare two `coalesce replay` JSON scoreboards (C15 week-over-week).
set -euo pipefail
if [ $# -ne 2 ]; then
  echo "usage: $0 <before.json> <after.json>" >&2
  exit 2
fi
before="$1"
after="$2"
coalesce replay --compare-before "$before" --compare-after "$after"