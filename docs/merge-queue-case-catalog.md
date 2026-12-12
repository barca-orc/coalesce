# Merge queue case catalog

Industry-informed scenarios for **Coalesce** design, engine fixtures, parser fixtures, and simulated-host tests.

**How to read coverage**

| Symbol | Meaning |
|--------|---------|
| ✅ | Covered by an engine `scenario.toml` today |
| 🔶 | Partially modeled (engine or docs only) |
| 🔌 | Effects / CI adapter (not pure engine) |
| 🧪 | Parser / monorepo fixture (`tests/fixtures/*` planned) |
| 🖥️ | Simulated host / integration harness |
| 📋 | Specified here; not implemented |

Cross-refs: engine fixtures → [`tests/fixtures/engine/`](../tests/fixtures/engine/); assumptions → [`engine-assumptions.md`](engine-assumptions.md); tracker → [`case-coverage.md`](case-coverage.md).

**Parser “zip” cases (01–12)** referenced in §Testing map to future `tests/fixtures/monorepo/case_XX/` trees (affected-target / blame), not the engine-only zip.

---

## Entry and eligibility

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 1 | PR armed before approval or before its own checks are green: waits, not batched | 📋→✅ | `waiting_for_prerequisites` fixture; `PrerequisitesMet` event |
| 2 | Approval withdrawn or changes requested while queued or in test | 🔌 | Webhook → `Dequeue`; in-test → cancel-batch policy (✅ `manual_dequeue_in_testing_cancel_batch`) |
| 3 | Draft, closed, or branch deleted while queued | 🔌 | Host signals → `Dequeue` |
| 4 | Blocking label added or required label removed while queued | 🔌 | Label poller → `Dequeue` |
| 5 | Conflicts with base branch at entry | 🔌 | VCS `mergeable` before `Enqueue` |
| 6 | Conflicts only with another queued PR, not base | 🔶 | `BatchTreeConflict` / `batch_tree_conflict_drops_pr` |
| 7 | Required-check list changes while PRs are in test | 🔌 | CI policy version + invalidate batch (A7-like) |
| 8 | Target branch changed or retargeted while queued | 🔌 | `Dequeue` or re-enqueue |
| 9 | Fork / bot PR with different permissions | 🔌 | Adapter gate before `Enqueue` |
| 10 | Same PR armed twice or re-armed after rejection with no new commit | ✅ | `duplicate_enqueue_idempotent` |

## Order and priority

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 11 | FIFO when nothing else applies | ✅ | Default queue order in all FIFO fixtures |
| 12 | Hotfix jumps ahead: interrupt running batch vs wait | ✅ | `hotfix_preempts_testing`, `priority_lane_hotfix` |
| 13 | Multiple queues / lanes feeding one branch | ✅ | `lane` on `Enqueue`; `multi_lane_separate_batches` |
| 14 | Starvation of low-priority PRs | ✅ | Priority ordering; `priority_low_drains_after_hotfixes` |
| 15 | Manual remove or reorder | ✅ | `manual_dequeue_*`, `manual_reorder_queue` |

## Batch formation

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 16 | Batch size cap respected | ✅ | `batch_size_three_drains_four`, `batch_size_five_drains_seven` |
| 17 | Below minimum batch size: wait for timeout then go | ✅ | `FormationDeadlineElapsed`, `formation_timeout_partial_batch` |
| 18 | Dynamic batch window (Zuul / Mergify) | ✅ | `min_batch_size`, `FormationDeadlineElapsed` |
| 19 | Stacked PRs stay together; reject bottom rejects stack | ✅ | `depends_on` on `Enqueue`; cascade eviction |
| 20 | Cross-PR / cross-repo `Depends-On` | ✅ | `WaitingForDependencies` until dep enqueued |
| 21 | Circular dependencies: land together or refuse | ✅ | Reject enqueue with cycle error |
| 22 | Textual conflict inside batch tree: who is dropped? | ✅ | `BatchTreeConflict` (adapter picks `drop_pr`; fixture drops tail) |
| 23 | Duplicate change: second PR empty after first applied | ✅ | `BatchRevisionEmpty`; `batch_revision_empty_duplicate` |
| 24 | Oversized / high-risk PR tested alone | ✅ | `max_batch_size_override` on `Enqueue` |

## Testing

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 25 | Tested tree equals landed tree; full suite on that tree | ✅ | `LandTestedRevision`, `parallel_tested_tree_lands_in_order` |
| 26 | Check runs in queue but not on PR | 🧪 | Zip case 11 |
| 27 | Queue runner ≠ PR runner | 🧪 | Zip case 10 |
| 28 | Check never reports: timeout → retry/reject; bors bisect on timeout | ✅ | `BatchCiTimedOut` → transient retry; `batch_ci_timed_out_retries` |
| 29 | Cancelled / skipped / neutral checks | 🔌 | Map to `CiFailureKind` / pass |
| 30 | Empty shard / silent test miss | 🧪 | Zip case 12 |
| 31 | Parallel speculative stacks (A, A+B, …); early fail resets behind | ✅ | `max_parallel_batches_two`, `parallel_fail_resets_behind` |
| 32 | Disjoint affected targets → parallel lanes; shared file joins all | 🧪 | Parser + scheduler |
| 33 | Affected-target misses deps (lockfile, config, migration) | 🧪 | Zip 02–05, 07 |
| 34 | Parallel-check cap and runner capacity under load | 🖥️ | Load / sim host |

## Failure handling and blame

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 35 | One PR broken alone on current tip (stale base) | 🧪 | Zip 03, 05; solo fail ✅ `solo_batch_ci_fail` |
| 36 | Two PRs pass alone, fail together | ✅🧪 | `two_pr_interaction`; zip 01, 02, 04, 07 |
| 37 | Three+ PRs to reproduce failure | ✅ | `three_pr_only_fails_together` — full retest after probes pass, then evict |
| 38 | Two independent culprits in one batch | ✅ | `two_culprits_bisect_evicts_both` |
| 39 | Flaky test: nobody rejected | ✅ | `retry_flake_transient`; zip 08 |
| 40 | Test pollution, no file link to culprit | 🧪 | Zip case 06 |
| 41 | Base branch already red | 🧪 | Zip case 09 |
| 42 | Infrastructure failure: retry, don’t blame | ✅ | `CiFailureKind::Transient` |
| 43 | Bisection skips re-testing cached halves | ✅ | `BisectState.pass_cache` short-circuit |
| 44 | Bisection on separate capacity | ✅ | `max_parallel_bisect_batches`; `bisect_parallel_separate_capacity` |
| 45 | Pending failure depth (hold culprit until behind finish) | ✅ | `pending_failure_depth`, `PendingFailure` status |
| 46 | Good PRs from failed batch re-queued in order | ✅ | `innocents_requeue_without_rearm`, `bisect_unknown_finds_bad_pr` |
| 47 | Re-arm unchanged after reject: block vs limit | ✅ | `block_reenqueue_without_new_arm`, `arm_generation` |
| 48 | Repeated rejections halt queue (e.g. after 3) | 📋→✅ | `queue_halt_after_failures` fixture |
| 49 | Quarantined flaky tests cannot fail batch | 🔌 | CI filter |
| 50 | Rejection message: job, test, cause, repro | 🔌 | `NotifyEvicted` payload |

## Base branch moves

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 51 | Push/admin merge on base while batch testing | ✅ | `target_branch_advanced_invalidates_testing_batch` |
| 52 | Force-push or revert on base | ✅ | `TargetBranchAdvanced { force }`; `target_branch_force_push` |
| 53 | New commit on queued PR mid-test | 🔌 | Dequeue + re-enqueue |
| 54 | Queued PR merged outside queue | 🔌 | `Dequeue` + `TargetBranchAdvanced` |
| 55 | Draft batch PR blocked by repo rules | 🔌 | Mergify dequeue reason |

## Landing

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 56 | Host refuses merge at last step | ✅ | `merge_failed_on_land` |
| 57 | Squash / merge / rebase preserves tested tree | 🔌 | VCS strategy |
| 58 | Partial landing then host error; reconcile next run | ✅ | `partial_batch_merge_host_error` |
| 59 | Commit message / co-authors / ticket keys after squash | 🔌 | VCS |
| 60 | Post-merge hooks run once | 🔌 | Effects idempotency |

## Freezes and incidents

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 61 | Scheduled freeze: queue and test, no land | 📋→✅ | `freeze_test_only` fixture |
| 62 | Instant freeze with hotfix exception | ✅ | `SetLandFreeze { merge_priority_gte }`; `freeze_allows_hotfix_priority` |
| 63 | Unfreeze: land without retest if base unchanged | ✅ | `land_without_retest`; `unfreeze_land_without_retest` |

## Queue robustness

| ID | Case | Coverage | Notes |
|----|------|----------|-------|
| 64 | Queue process dies; rebuild state, no double-merge | 🖥️ | Snapshot persistence |
| 65 | Overlapping queue runs: single actor | 🖥️ | Leader election |
| 66 | Host API rate limits, reorder, duplicate events | 🖥️ | Event dedup |
| 67 | CI provider down: pause, don’t reject | 📋→✅ | `ci_provider_down_pause` fixture |
| 68 | Host action refused; run continues | 🖥️ | Best-effort notify |

### What the parser zip covers today

Zip emphasizes **blame** cases: 26, 27, 30, 33, 35, 36, 39–41. Gaps called out in the original list: 37, 38, 22, 19, 23, 42 (beyond transient retry), and **lifecycle / robustness 51–68** (need simulated host).

---

## Sources

### Mergify

- [Merge queue lifecycle](https://docs.mergify.com/merge-queue/lifecycle)
- [Dequeue reason condition (changelog 2023-09-01)](https://docs.mergify.com/changelog/2023-09-01-add-condition-queue-dequeue-reason/)
- [Branch update failure unqueue reason (2023-09-12)](https://docs.mergify.com/changelog/2023-09-12-new-unqueue-reason-for-branch-update-failure/)
- [Draft PR creation failure reason (2026-08-25)](https://docs.mergify.com/changelog/2026-08-25-clearer-reason-when-the-merge-queue-cant-create-the-draft-pull-request/)
- [Docs index (`llms.txt`)](https://docs.mergify.com/llms.txt)

### GitHub

- [Merging a pull request with a merge queue](https://docs.github.com/en/enterprise-server@3.17/pull-requests/how-tos/merge-and-close-pull-requests/merging-a-pull-request-with-a-merge-queue)

### Trunk Merge Queue

- [Anti-flake protection](https://docs.trunk.io/merge-queue/concepts-and-optimizations/anti-flake-protection)
- [Pending failure depth](https://docs.trunk.io/merge-queue/optimizations/pending-failure-depth)

### bors-ng

- [Reference](https://github.com/bors-ng/bors-ng.github.io/blob/e87e702fff1a5fd338dfd449d3f64845db4252b3/reference.md)
- [Flow example](https://www.github.com/bors-ng/bors-ng/blob/master/FLOW_EXAMPLE.md)
- [Timeout bisection issue #1506](https://redirect.github.com/bors-ng/bors-ng/issues/1506)

### Shopify

- [Successfully merging the work of 1000+ developers](https://shopify.engineering/successfully-merging-work-1000-developers)
- [Introducing the merge queue](https://shopify.engineering/introducing-the-merge-queue)

### Graphite

- [Merge queues, flaky tests, and deployment](https://graphite.com/guides/merge-queues-flaky-tests-deployment)

### Other (informed list; links not recovered)

Zuul gating docs, Aviator batch docs, GitHub merge queue settings, Uber SubmitQueue — treat as design references until links are reattached in [`case-coverage.md`](case-coverage.md).