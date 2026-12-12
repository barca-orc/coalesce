# Engine completion rubric (7 axes → 9/10)

Tracks the seven dimensions from merge-queue engine readiness reviews. **9/10** means each axis has explicit gates in CI/docs, not opinion.

**Overall:** five axes meet the written bar today; **evidence for breadth** meets the **≥85%** CI gate but not a zero-residual bar; **adapter contract** is **runtime-enforced** (not type-level). See score column.

| Axis | 9/10 bar | Evidence in repo | Score |
|------|-----------|------------------|-------|
| Core queue path | Zero failures on 3k×2 core fuzz; no duplicate PR lands; pinned regressions clean | `fuzz_hardening_gate_3000` (**100%**), `fuzz_smoke_sample`, `fuzz_regression_seeds_clean`, `fuzz_no_duplicate_pr_land_across_batches` | **9** |
| Failure / bisect | Core fuzz clean; bisect seeds pinned; belief skews probes | Seeds 30, 118, 485, 745 (**core**); 485/745 (**extended**); `bisect_skewed_belief_probes_pr3`, `pending_failure_depth_delays_bisect`; `build_failure_attribution` + `probe_order_from_imports` test | **9** |
| Scenario breadth | 56/56 engine-owned catalog fixtures | `all_engine_fixtures`, `docs/case-coverage.md` | **9** |
| Evidence for breadth | Extended random-order fuzz; gate **≥85%**; harness vs engine triaged | `fuzz_extended_event_gate_1000`, `fuzz_extended_control_plane_event_coverage`, [`fuzz-extended-evidence.md`](fuzz-extended-evidence.md) | **8** (gate yes; ~15% seeds not individually closed) |
| Restart / recovery | Snapshot replay + host reconcile + land-ack restart | `durability_replay`, `fuzz_checkpoint_replay_*`, `host_recovery::*`, `reconcile::tests` (cold, stale merge, suite pass/fail, mid-bisect, hand-merge) | **9** (engine planner); effects drain loop = Tier B |
| Adapter contract (A14) | Land-before-tree; `StartBatch::base_revision` | `adapter_may_execute`, `AdapterApprovedCommand`, `adapter_contract` tests, `fuzz_harness` land gate, `host_recovery` | **8–9** (typed approval wrapper; engine still emits commands freely) |
| Design | Pure events-in / commands-out | `coalesce-engine` boundary | **9** |

## Host recovery (beyond engine 9/10)

Tier **B/C** (effects draining, GitHub/Depot cold start, decision apply) lives in `coalesce-effects` / connectors / runner — not required for engine-axis 9/10. Runner progress: live dispatch (`HostRuntime`), `decision_apply` → `Dequeue` on next tick, Depot-aware `sync-host`.

## Commands

```bash
cargo test -p coalesce-engine
cargo test -p coalesce-effects attribution_build
```