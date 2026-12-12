# Engine completion rubric (7 axes → 9/10)

Tracks the seven dimensions from merge-queue engine readiness reviews. **9/10** means each axis has explicit gates in CI/docs, not opinion.

| Axis | 9/10 bar | Evidence in repo |
|------|-----------|------------------|
| Core queue path | Zero failures on 3k×2 core fuzz; no duplicate PR lands; pinned regressions clean | `fuzz_hardening_gate_3000` (**100%**), `fuzz_smoke_sample`, `fuzz_regression_seeds_clean`, `fuzz_no_duplicate_pr_land_across_batches` |
| Failure / bisect | Same gates under core fuzz; overlapping-bisect seeds pinned | Seeds 30, 118, 485, 745; fixtures `bisect_*`, `pending_failure_*` |
| Scenario breadth | All engine-owned catalog rows (#1–68 engine slice) implemented | `docs/case-coverage.md` (56 fixtures); gaps: adapter-only 🔌 rows |
| Evidence for breadth | **Extended** random-order fuzz covers control-plane + enqueue variants; gate ≥85% | `fuzz_extended_event_gate_1000` (**57%** floor, target 85%); `fuzz_extended_control_plane_event_coverage` (timeouts, target move/force, freeze, dequeue, reorder, red base, CI down); `FuzzProfile::Extended` |
| Restart / recovery | Snapshot JSON + replay from checkpoint on fixtures **and** fuzz event logs; host land-ack after restart | `durability_replay`, `fuzz_checkpoint_replay_matches_continuous`, `host_recovery::host_restart_replays_land_acks_after_snapshot` |
| Adapter contract (A14) | Simulator enforces land-in-flight before new tree/formation events; tested batch == land PR set | `coalesce_engine::fuzz_harness` land gating + `tested == landing` check; `docs/engine-assumptions.md` A14 |
| Design | Pure events-in / commands-out; no I/O in engine | `coalesce-engine` crate boundary; unchanged |

## Host recovery (beyond engine 9/10)

Tier **B/C** (effects draining, GitHub/Depot cold start) lives in `coalesce-effects` / connectors — not scored on engine axes until a `coalesce-host` loop lands.

## Commands

```bash
cargo test -p coalesce-engine
```