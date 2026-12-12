# Engine completion rubric (7 axes → 9/10)

Tracks the seven dimensions from merge-queue engine readiness reviews. **9/10** means each axis has explicit gates in CI/docs, not opinion.

| Axis | 9/10 bar | Evidence in repo |
|------|-----------|------------------|
| Core queue path | Zero failures on 3k×2 core fuzz; no duplicate PR lands; pinned regressions clean | `fuzz_hardening_gate_3000` (**100%**), `fuzz_smoke_sample`, `fuzz_regression_seeds_clean`, `fuzz_no_duplicate_pr_land_across_batches` |
| Failure / bisect | Same gates under **core** fuzz; overlapping-bisect seeds pinned | Seeds 30, 118, 485, 745 on **core**; 485/745 also clean on **extended** regression; fixtures `bisect_*`, `pending_failure_*` |
| Scenario breadth | All **engine-owned** catalog rows implemented (56/56); 🔌/🧪/🖥️ rows out of crate scope | `all_engine_fixtures`, `docs/case-coverage.md` |
| Evidence for breadth | **Extended** random-order fuzz covers control-plane + enqueue variants; gate ≥85% | `fuzz_extended_event_gate_1000` (≥**85%**); `fuzz_extended_control_plane_event_coverage`; residual triage in [`fuzz-extended-evidence.md`](fuzz-extended-evidence.md) |
| Restart / recovery | Snapshot JSON + replay from checkpoint on fixtures **and** fuzz event logs; host land-ack after restart | `durability_replay`, `fuzz_checkpoint_replay_matches_continuous`, `fuzz_extended_checkpoint_replay_sample`, `host_recovery::*` |
| Adapter contract (A14) | Land-before-tree in types; simulator enforces land-in-flight | `adapter_may_execute`, `StartBatch::base_revision`, `fuzz_harness`, `host_recovery` |
| Design | Pure events-in / commands-out; no I/O in engine | `coalesce-engine` crate boundary; unchanged |

## Host recovery (beyond engine 9/10)

Tier **B/C** (effects draining, GitHub/Depot cold start) lives in `coalesce-effects` / connectors — not scored on engine axes until a `coalesce-host` loop lands.

## Commands

```bash
cargo test -p coalesce-engine
```