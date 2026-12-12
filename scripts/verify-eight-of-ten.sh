#!/usr/bin/env bash
# Local gate bundle aligned with docs/eight-of-ten.md (target ≥8/10 evidence).
set -euo pipefail
cd "$(dirname "$0")/.."

echo "== fmt =="
cargo fmt --all -- --check

echo "== clippy =="
cargo clippy --workspace --all-targets -- -D warnings

echo "== workspace tests =="
cargo test --workspace

echo "== C13 replay harness =="
cargo test -p coalesce-runner --test failure_replay_corpus
cargo test -p coalesce-blame --test batch_blame_fixtures

echo "== engine fuzz gates =="
cargo test -p coalesce-engine --test fuzz_simulator fuzz_hardening_gate_3000
cargo test -p coalesce-engine --test fuzz_simulator fuzz_extended_event_gate_1000
cargo test -p coalesce-engine --test engine_fixtures

echo "OK: verify-eight-of-ten"