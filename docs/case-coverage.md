# Case coverage tracker (1–68)

Rolling status for [`merge-queue-case-catalog.md`](merge-queue-case-catalog.md). Update when adding fixtures or adapters.

**Totals** (update after changes): engine ✅ **38** · partial 🔶 **6** · remaining 📋/🔌/🧪/🖥️ **24**

| ID | Status | Engine fixture / artifact |
|----|--------|---------------------------|
| 1 | ✅ | `waiting_for_prerequisites` |
| 2 | 🔶 | `manual_dequeue_in_testing_cancel_batch` (+ 🔌 webhook) |
| 3 | 🔌 | — |
| 4 | 🔌 | — |
| 5 | 🔌 | — |
| 6 | 🔶 | `batch_tree_conflict_drops_pr` (queue-only conflict with base is 🔌) |
| 7 | 🔌 | — |
| 8 | 🔌 | — |
| 9 | 🔌 | — |
| 10 | ✅ | `duplicate_enqueue_idempotent` |
| 11 | ✅ | implicit FIFO fixtures |
| 12 | 🔶 | `priority_lane_hotfix` |
| 13 | 📋 | — |
| 14 | 📋 | — |
| 15 | ✅ | `manual_dequeue_pending`, `manual_dequeue_in_*` |
| 16 | ✅ | `batch_size_three_drains_four`, `batch_size_five_drains_seven` |
| 17 | ✅ | `formation_timeout_partial_batch`, `formation_flush_partial_batch` |
| 18 | 📋 | — |
| 19 | ✅ | `stacked_prs_batch_together`, `stack_evict_bottom_cascades` |
| 20 | ✅ | `cross_pr_dep_waits_enqueue` |
| 21 | ✅ | unit test `circular_dep_enqueue_rejected` |
| 22 | ✅ | `batch_tree_conflict_drops_pr` |
| 23 | 📋 | — |
| 24 | 📋 | — |
| 25 | 🔌 | — |
| 26 | 🧪 | monorepo zip 11 |
| 27 | 🧪 | monorepo zip 10 |
| 28 | 🔶 | `retry_flake_transient` |
| 29 | 🔌 | — |
| 30 | 🧪 | monorepo zip 12 |
| 31 | 🔶 | `max_parallel_batches_two` |
| 32 | 🧪 | — |
| 33 | 🧪 | monorepo zip 02–05, 07 |
| 34 | 🖥️ | — |
| 35 | ✅🧪 | `solo_batch_ci_fail` + zip 03, 05 |
| 36 | ✅🧪 | `two_pr_interaction` + zip 01, 02, 04, 07 |
| 37 | ✅ | `three_pr_only_fails_together` (n-way full retest → evict all) |
| 38 | ✅ | `two_culprits_bisect_evicts_both` |
| 39 | ✅ | `retry_flake_transient` |
| 40 | 🧪 | zip 06 |
| 41 | 🧪 | zip 09 |
| 42 | ✅ | `Transient` kind |
| 43 | ✅ | `bisect_pass_cache` + unit test `bisect_pass_cache_skips_duplicate_probe_start` |
| 44 | 📋 | — |
| 45 | ✅ | `pending_failure_depth_delays_bisect` |
| 46 | ✅ | `innocents_requeue_without_rearm`, `bisect_unknown_finds_bad_pr` |
| 47 | 📋 | — |
| 48 | ✅ | `queue_halt_after_failures` |
| 49 | 🔌 | — |
| 50 | 🔌 | — |
| 51 | ✅ | `target_branch_advanced_invalidates_testing_batch` |
| 52 | 📋 | — |
| 53 | 🔌 | — |
| 54 | 🔌 | — |
| 55 | 🔌 | — |
| 56 | ✅ | `merge_failed_on_land` |
| 57 | 🔌 | — |
| 58 | 📋 | — |
| 59 | 🔌 | — |
| 60 | 🔌 | — |
| 61 | ✅ | `freeze_test_only` |
| 62 | 📋 | — |
| 63 | 📋 | — |
| 64 | 🖥️ | — |
| 65 | 🖥️ | — |
| 66 | 🖥️ | — |
| 67 | ✅ | `ci_provider_down_pause` |
| 68 | 🖥️ | — |

## Work queue (suggested order)

1. **Engine** — 44 bisect capacity, 18 dynamic batch window, 13 multi-lane
2. **Parser zip** — monorepo cases 01–12 under `tests/fixtures/monorepo/`
3. **Effects** — 5, 8, 55, 56 strategies, 50 notify payload
4. **Sim host** — 64–68, 34, 54