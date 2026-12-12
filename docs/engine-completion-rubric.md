# Engine completion rubric (7 axes → 9/10)

Tracks the seven dimensions from merge-queue engine readiness reviews. **9/10** means each axis has explicit gates in CI/docs, not opinion.

**Overall:** all seven axes meet the written **9/10** bar on current CI gates (extended fuzz **≥95%**, not zero-residual). See score column.

| Axis | 9/10 bar | Evidence in repo | Score |
|------|-----------|------------------|-------|
| Core queue path | Zero failures on 3k×2 core fuzz; no duplicate PR lands; pinned regressions clean | `fuzz_hardening_gate_3000` (**100%**), `fuzz_smoke_sample`, `fuzz_regression_seeds_clean`, `fuzz_no_duplicate_pr_land_across_batches` | **9** |
| Failure / bisect | Core fuzz clean; bisect seeds pinned; belief skews probes | Seeds 30, 118, 485, 745 (**core**); 485/745/915 (**extended**); `bisect_skewed_belief_probes_pr3`, `pending_failure_depth_delays_bisect`; `build_failure_attribution` + `probe_order_from_imports` test | **9** |
| Scenario breadth | 56/56 engine-owned catalog fixtures | `all_engine_fixtures`, `docs/case-coverage.md` | **9** |
| Evidence for breadth | Extended random-order fuzz; gate **≥95%**; harness vs engine triaged | `fuzz_extended_event_gate_1000`, `find_fuzz_fail` example, [`fuzz-extended-evidence.md`](fuzz-extended-evidence.md) | **9** (~2% residual; mostly `PendingFailure` bisect drain) |
| Restart / recovery | Snapshot replay + host reconcile + land-ack restart | `durability_replay`, `fuzz_checkpoint_replay_*`, `host_recovery::*`, `reconcile::tests` (cold, stale merge, suite pass/fail, mid-bisect, hand-merge) | **9** (engine planner); effects drain loop = Tier B |
| Adapter contract (A14) | Land-before-tree; `StartBatch::base_revision` | `adapter_may_execute`, `AdapterApprovedCommand`, `fuzz_harness` land gate, `host_recovery`, runner `adapter_deferred_land_before_tree` (`adapter_gate_dispatch` test) | **9** (effects boundary enforces deferral; engine may still emit early) |
| Design | Pure events-in / commands-out | `engine_boundary` test, crate manifest, `engine-assumptions.md` | **9** |

## Host recovery (beyond engine 9/10)

Tier **B/C** (effects draining, GitHub/Depot cold start, decision apply) lives in `coalesce-effects` / connectors / runner — not required for engine-axis 9/10. Runner progress: live dispatch (`HostRuntime`), `decision_apply` → `Dequeue` on next tick, Depot-aware `sync-host`.

## Commands

```bash
cargo test -p coalesce-engine
cargo test -p coalesce-effects attribution_build
```