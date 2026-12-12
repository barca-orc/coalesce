#!/usr/bin/env bash
# Copy a batch-blame case tree into failure-replay-corpus (C13 prod import helper).
set -euo pipefail
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
if [ $# -lt 1 ]; then
  echo "usage: $0 <case-dir-name> [case-dir-name ...]" >&2
  echo "example: $0 08-flake 09-red-develop-hides-a-real-failure" >&2
  exit 2
fi
src_root="$repo_root/tests/fixtures/batch-blame-cases/cases"
dst_root="$repo_root/tests/fixtures/failure-replay-corpus/cases"
mkdir -p "$dst_root"
for name in "$@"; do
  src="$src_root/$name"
  dst="$dst_root/$name"
  if [ ! -d "$src" ]; then
    echo "missing: $src" >&2
    exit 1
  fi
  rm -rf "$dst"
  cp -R "$src" "$dst"
  if [ ! -f "$dst/replay.json" ]; then
    echo '{}' > "$dst/replay.json"
    echo "hint: add replay.json { \"no_fix\": true } for prod no-fix rows in $dst" >&2
  fi
  echo "imported $name -> $dst"
done
echo "verify: coalesce replay --failure-corpus $dst_root"