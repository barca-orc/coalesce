# Case coverage tracker (1–68)

Rolling status for [`merge-queue-case-catalog.md`](merge-queue-case-catalog.md). Update when adding fixtures or adapters.

**Totals** (update after changes): engine ✅ **56** · partial 🔶 **0** (engine scope) · remaining 🔌/🧪/🖥️ **13**

Engine-owned catalog rows are **done** (fixture or unit test). Remaining rows need **effects**, **parser zip**, or **sim host** (not the pure engine).

| ID | Status | Engine fixture / artifact |
|----|--------|---------------------------|
| 1 | ✅ | `waiting_for_prerequisites` |
| 2 | ✅ | `manual_dequeue_in_testing_cancel_batch` (🔌 webhook adapter separate) |
| 3 | 🔌 | — |
| 4 | 🔌 | — |
| 5 | 🔌 | — |
| 6 | ✅ | `batch_tree_conflict_drops_pr` (base conflict at entry is 🔌) |
| 7 | 🔌 | — |
| 8 | 🔌 | — |
| 9 | 🔌 | — |
| 10 | ✅ | `duplicate_enqueue_idempotent` |
| 11 | ✅ | implicit FIFO fixtures |
| 12 | ✅ | `priority_lane_hotfix`, `hotfix_preempts_testing` |
| 13 | ✅ | `multi_lane_separate_batches` |
| 14 | ✅ | `priority_low_drains_after_hotfixes` |
| 15 | ✅ | `manual_dequeue_*`, `manual_reorder_queue` |
| 16 | ✅ | `batch_size_three_drains_four`, `batch_size_five_drains_seven` |
| 17 | ✅ | `formation_timeout_partial_batch`, `formation_flush_partial_batch` |
| 18 | ✅ | `min_batch_size_formation_window` |
| 19 | ✅ | `stacked_prs_batch_together`, `stack_evict_bottom_cascades` |
| 20 | ✅ | `cross_pr_dep_waits_enqueue` |
| 21 | ✅ | unit test `circular_dep_enqueue_rejected` |
| 22 | ✅ | `batch_tree_conflict_drops_pr` |
| 23 | ✅ | `batch_revision_empty_duplicate` |
| 24 | ✅ | `solo_batch_size_override` |
| 25 | ✅ | `parallel_tested_tree_lands_in_order`, land-by-revision invariant |
| 26 | 🧪 | monorepo zip 11 |
| 27 | 🧪 | monorepo zip 10 |
| 28 | ✅ | `retry_flake_transient`, `batch_ci_timed_out_retries` |
| 29 | 🔌 | — |
| 30 | 🧪 | monorepo zip 12 |
| 31 | ✅ | `max_parallel_batches_two`, `parallel_fail_resets_behind` |
| 32 | 🧪 | — |
| 33 | 🧪 | monorepo zip 02–05, 07 |
| 34 | 🖥️ | — |
| 35 | ✅🧪 | `solo_batch_ci_fail` + zip 03, 05 |
| 36 | ✅🧪 | `two_pr_interaction` + zip 01, 02, 04, 07 |
| 37 | ✅ | `three_pr_only_fails_together` |
| 38 | ✅ | `two_culprits_bisect_evicts_both` |
| 39 | ✅ | `retry_flake_transient` |
| 40 | 🧪 | zip 06 |
| 41 | ✅🧪 | `base_branch_red_halts_queue`, `base_branch_broken_base_ci_kind`; zip 09 blame |
| 42 | ✅ | `Transient` kind |
| 43 | ✅ | `bisect_half_then_isolate`, `bisect_pass_cache_skips_duplicate_probe_start` |
| 44 | ✅ | `bisect_parallel_separate_capacity` |
| 45 | ✅ | `pending_failure_depth_delays_bisect` |
| 46 | ✅ | `innocents_requeue_without_rearm`, `bisect_unknown_finds_bad_pr` |
| 47 | ✅ | unit test `reenqueue_without_new_arm_blocked` |
| 48 | ✅ | `queue_halt_after_failures` |
| 49 | 🔌 | — |
| 50 | 🔌 | — |
| 51 | ✅ | `target_branch_advanced_invalidates_testing_batch` |
| 52 | ✅ | `target_branch_force_push` |
| 53 | 🔌 | — |
| 54 | 🔌 | — |
| 55 | 🔌 | — |
| 56 | ✅ | `merge_failed_on_land` |
| 57 | 🔌 | — |
| 58 | ✅ | `partial_batch_merge_host_error` |
| 59 | 🔌 | — |
| 60 | 🔌 | — |
| 61 | ✅ | `freeze_test_only` |
| 62 | ✅ | `freeze_allows_hotfix_priority` |
| 63 | ✅ | `unfreeze_land_without_retest` |
| 64 | 🖥️ | — |
| 65 | 🖥️ | — |
| 66 | 🖥️ | — |
| 67 | ✅ | `ci_provider_down_pause` |
| 68 | 🖥️ | — |

## Work queue (non-engine)

1. **Parser zip** — monorepo cases 01–12 under `tests/fixtures/monorepo/`
2. **Effects** — 3–5, 7–9, 25, 29, 49–50, 53–55, 57, 59–60
3. **Sim host** — 34, 64–68, 54