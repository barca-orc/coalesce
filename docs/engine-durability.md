# Engine durability and replay

The merge-queue engine is **pure**: all state lives in [`EngineSnapshot`](../crates/coalesce-engine/src/state.rs). Hosts may persist snapshots and append [`EngineEvent`](../crates/coalesce-engine/src/event.rs) logs across process restarts.

## Guarantees tested today

| Check | Test |
|--------|------|
| JSON round-trip of snapshot | `durability_replay::snapshot_json_round_trip_preserves_state` |
| Replay event tail from mid-log checkpoint | `durability_replay::replay_from_snapshot_matches_continuous_event_log` |
| Every `tests/fixtures/engine/*/scenario.toml` replays from midpoint | `engine_fixtures::all_engine_fixtures_replay_from_midpoint` |
| Red-base behaviour survives replay | `durability_replay::base_branch_red_fixture_replay_checkpoint` |

## Host integration pattern

1. On each successful `Engine::step`, persist `StepResult.snapshot` (or only on checkpoint intervals).
2. On restart, `Engine::from_snapshot(stored)`.
3. Drain outstanding effects from stored `commands`, then continue applying external events.

## Catalog #41 (red base / zip 09)

| Signal | Engine input |
|--------|----------------|
| Default branch unhealthy | `TargetBranchHealth { red: true }` |
| CI classifies tip failure | `BatchCiFailed { kind: BrokenBase, .. }` |

While `target_branch_red` is set or `BrokenBase` is reported, failures **reset batch members to `Pending`** and set **`queue_halted`** without evicting queued PRs. Clear with `TargetBranchHealth { red: false }` and `ResumeQueue` when the tip is green again.

Zip **09** blame artefacts remain in the effects/parser layer; engine fixtures cover scheduling behaviour only.