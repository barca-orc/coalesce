# Engine core state machine — completion status

Last verified: `cargo test -p coalesce-engine` (unit, fixtures, durability, fuzz gates).

See **[`engine-completion-rubric.md`](engine-completion-rubric.md)** for the 9/10 scorecard.

## Catalog coverage

- **56 / 56** engine-owned `scenario.toml` fixtures pass (`all_engine_fixtures`).
- Case tracker: [`docs/case-coverage.md`](case-coverage.md).

## Correctness gates

| Invariant area | Evidence |
|----------------|----------|
| Batch formation / flush / min size | Fixtures + unit tests |
| Parallel speculative base / land order | `parallel_*` unit tests + fuzz regression seeds |
| Bisect (session, foreign, drain) | `bisect_*` fixtures + fuzz seeds 118, 485, 745 |
| Failure attribution (parallel base defer) | Seed 30 regression + `parallel_stack_failure_defers_until_base_batch_verdict` |
| Red base (no wrongful evict) | `base_branch_red_*` fixtures |
| Durability / replay | `all_engine_fixtures_replay_from_midpoint`, `durability_replay`, `fuzz_checkpoint_replay_matches_continuous` |
| Core property fuzz | `fuzz_smoke_sample` (seeds 1..200), `fuzz_hardening_gate_3000` (**0** failures, seeds 1..3000 × bad% 0/25), `PR landed twice` harness check |
| Extended event fuzz | `fuzz_extended_event_gate_1000` (≥**57%**, target **85%**); `fuzz_extended_control_plane_event_coverage` (timeout, target move, freeze, dequeue, reorder, red base, CI down) |
| Host land-ack restart | `host_recovery::host_restart_replays_land_acks_after_snapshot` |
| Host reconcile (cold / stale) | `reconcile::tests`, `reconcile_to_events` + A15 in `engine-assumptions.md` |
| Adapter A14 (simulator) | `fuzz_harness` land-in-flight + tested/landing parity; `adapter_contract` + `StartBatch::base_revision` |

## Known non-engine scope (not gaps in core)

- Monorepo zip blame cases — **parser** paths; engine scheduling covered separately.
- GitHub/Depot I/O — `coalesce-effects` / connectors.
- Production host cold start — see rubric Tier B/C.

## Open work toward 9/10 on all axes

1. Raise `fuzz_extended_event_gate_1000` to **85%** (fix extended-interaction bugs; dup `RunCi` / `PendingFailure` stalls).
3. Implement host recovery loop (checkpoint + command drain + event catch-up).
4. Optional: engine snapshot field for “land in flight” so adapters can defer `StartBatch` without guessing.