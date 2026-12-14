# Engine scenario catalog (first wave)

Standard merge-queue cases to drive **fixture TOMLs** under `tests/fixtures/engine/<id>/`. Each scenario should cite assumptions from [`engine-assumptions.md`](engine-assumptions.md).

**Legend:** ✅ implemented · 📋 specced · 🔮 later

**Priority:** **P0** = needed for a credible engine before any GitHub adapter · **P1** = common production behavior · **P2** = policy variants / scale

---

## P0 — Happy path

### `solo_happy_path` ✅ P0

| | |
|--|--|
| **Story** | One PR in queue; batch forms, CI green, lands on target. |
| **Assumptions** | A1, A2, A5 (`max_batch_size = 1` *or* `FlushBatchFormation` after enqueue) |
| **Given** | Empty queue, `max_batch_size ≥ 1` |
| **When** | `Enqueue(1)` → revision ready → `BatchCiPassed` → `MergeSucceeded(1)` |
| **Then** | PR 1 `merged`; one `StartBatch`, one `RunCi`, one `MergePullRequest` |
| **Why first** | Baseline transition table; every other case diffs against this. |

### `two_pr_batch_happy_path` ✅ P0

| | |
|--|--|
| **Story** | Two PRs batched together; combined CI passes; both merge (order TBD: strict FIFO one-by-one vs batch land). |
| **Assumptions** | A2, A5, A6 |
| **Given** | `max_batch_size = 2` |
| **When** | Enqueue 1, 2 → combined CI pass |
| **Then** | Both `merged` (document merge order: currently engine marks both `ReadyToMerge` and emits merge commands in queue order). |
| **Why first** | Default “merge queue batches successfully” behavior. |

### `formation_flush_partial_batch` ✅ P0

| | |
|--|--|
| **Story** | Only one PR waiting but `max_batch_size > 1`; operator/timer flushes formation so CI starts without a full batch. |
| **Assumptions** | A5 |
| **When** | `Enqueue(1)` → `FlushBatchFormation` → CI pass → merge |
| **Then** | PR 1 `merged`; `StartBatch` only after flush. |
| **Why first** | Real queues cannot wait forever for N PRs. |

---

## P0 — CI failure & eviction

### `two_pr_interaction` ✅ P0

| | |
|--|--|
| **Story** | Combined CI fails with `CiFailureKind::Interaction`; queue head solo-retests and merges; tail evicted. |
| **Assumptions** | A3, A4, A5 |
| **Fixture** | `tests/fixtures/engine/two_pr_interaction/` |
| **Policy** | `FavorQueueHeadOnInteraction` |

### `multi_pr_unknown_failure_evict_all` ✅ P0

| | |
|--|--|
| **Story** | Batch of 2+ fails with `CiFailureKind::Unknown` (infra flake, unclear culprit, or policy does not split). |
| **Assumptions** | A2, A3 (negative: do **not** treat as interaction) |
| **When** | Enqueue 1, 2 → `BatchCiFailed { kind: Unknown }` |
| **Then** | PR 1 and 2 `evicted`; `NotifyEvicted` for each; **no** solo retest. |
| **Why first** | Safe default when CI cannot classify; contrasts with interaction case. |

### `solo_batch_ci_fail` ✅ P0

| | |
|--|--|
| **Story** | Single-PR batch fails CI (broken change despite A1 — or A1 waived). |
| **Assumptions** | A1 optional, A2 |
| **When** | Solo batch → `BatchCiFailed { kind: Unknown }` |
| **Then** | PR `evicted`; queue can start next pending PR if any. |

### `interaction_head_solo_also_fails` ✅ P1

| | |
|--|--|
| **Story** | After interaction split, favored head’s **solo** batch fails (head was actually bad, or base moved). |
| **Assumptions** | A3 challenged — misclassified interaction |
| **When** | Interaction split → solo batch → `BatchCiFailed` |
| **Then** | Head `evicted` (today: same as any solo fail); document whether tail gets reconsidered (**should not** automatically). |
| **Why** | Prevents blind trust in “favor head” when classification is wrong. |

---

## P0 — Queue membership

### `manual_dequeue_pending` ✅ P0

| | |
|--|--|
| **Story** | Author or bot removes PR from queue while still `Pending`. |
| **When** | `Enqueue(1)` → `Dequeue(1, reason)` before batch starts |
| **Then** | PR `evicted`; no `StartBatch` if formation empty / no other PRs. |

### `manual_dequeue_in_forming_batch` ✅ P1

| | |
|--|--|
| **Story** | PR removed while batch is still `Forming` (reform: drop PR, continue with remainder). |
| **Assumptions** | A8 |
| **Fixture** | `manual_dequeue_in_forming_batch` |

### `manual_dequeue_in_testing_cancel_batch` ✅ P1

| | |
|--|--|
| **Story** | PR removed while batch is `Testing`; batch cancelled, siblings return to `Pending`. |
| **Assumptions** | A8 (cancel-batch) |
| **Fixture** | `manual_dequeue_in_testing_cancel_batch` |

### `duplicate_enqueue_idempotent` ✅ P1

| | |
|--|--|
| **When** | `Enqueue(1)` twice |
| **Then** | Still one queue entry; still one batch slot. |

---

## P1 — Target branch & lifecycle

### `target_branch_advanced_invalidates_testing_batch` ✅ P1

| | |
|--|--|
| **Story** | Another commit lands on `develop` while a batch is in `Testing` (external merge, admin push, or previous PR merged outside engine). |
| **Assumptions** | A7 |
| **When** | Batch testing → `TargetBranchAdvanced` |
| **Then** | Testing batch `Failed`; PRs `Pending`; new `StartBatch` after `maybe_start_batch` (see A7). |
| **Why first among P1** | ubiquitous in real GitHub; engine must not merge on stale speculative SHAs. |

### `merge_then_drain_queue` ✅ P1

| | |
|--|--|
| **Story** | PR 1 merges; PR 2 (still pending) should batch against **new** base without manual re-enqueue. |
| **When** | Solo or batch merge success → `MergeSucceeded(1)` + `TargetBranchAdvanced` (or implicit base bump) |
| **Then** | PR 2 eventually gets new speculative batch; document coupling to A7. |

### `merge_failed_on_land` ✅ P1

| | |
|--|--|
| **Story** | Batch CI passed but Git merge conflicts / branch protection rejects merge. |
| **When** | `ReadyToMerge` → `MergeFailed { reason }` |
| **Then** | PR `evicted` (today’s behavior); consider future `Pending` + rebase policy. |

---

## P1 — Concurrency & capacity

### `max_batch_size_one_serial` ✅ P1

| | |
|--|--|
| **Given** | `max_batch_size = 1` |
| **When** | Enqueue 1, 2 in sequence, each flushed or auto-started |
| **Then** | Strict serial: merge 1 before batch 2 starts testing. |

### `max_parallel_batches_two` ✅ P1

| | |
|--|--|
| **Given** | `max_parallel_batches = 2`, `max_batch_size = 2` |
| **When** | Stack A `[1,2]` testing, then stack B `[3,4]` starts before A finishes |
| **Fixture** | `max_parallel_batches_two` |

---

## P1 — Batch sizing & resilience

### `batch_size_three_drains_four` ✅

| | |
|--|--|
| **Given** | `max_batch_size = 3`, four PRs enqueued |
| **When** | First batch `[1,2,3]` lands, PR4 flushed in a solo follow-up batch |
| **Fixture** | `batch_size_three_drains_four` |

### `bisect_unknown_finds_bad_pr` ✅

| | |
|--|--|
| **Policy** | `standard` (default): unknown multi-PR → **binary bisect** (A8) |
| **Story** | Four PRs; PR3 alone is bad; bisect isolates and evicts it; others merge |
| **Fixture** | `bisect_unknown_finds_bad_pr` |

### `retry_flake_transient` ✅

| | |
|--|--|
| **Given** | `max_ci_attempts = 3`, `CiFailureKind::Transient` |
| **When** | Two flakes then pass on same revision |
| **Fixture** | `retry_flake_transient` (A9) |

The default validated queue isolates shared CI failures before considering eviction. It samples up to six pairs after a repeated combined failure when all smaller probes passed.

**Legacy policies when solo target validation is disabled (`batch_failure_policy`):**

| Value | Behavior |
|-------|----------|
| `standard` (**default**) | `Interaction` → favor queue head; unknown multi-PR → bisect |
| `evict_all` | Always evict entire batch |
| `bisect_on_unknown` | Bisect only; interaction evicts all |
| `favor_queue_head_on_interaction` | Interaction split only; unknown multi-PR evicts all |

---

## P2 — Edge cases & scale ✅

### `misclassified_interaction` ✅

| | |
|--|--|
| **Story** | Sole bad PR / good tail, but CI sends `Interaction` → no bisect; tail evicted without solo proof |
| **Fixture** | `misclassified_interaction/` (+ README) |

### `priority_lane_hotfix` ✅

| | |
|--|--|
| **Story** | Hotfix `priority=100` batches before FIFO PRs `[1,2]` → first batch `[99,1]` |
| **Assumptions** | A6 (priority ordering) |
| **Fixture** | `priority_lane_hotfix` |

### `integration_only_in_mq` ✅

| | |
|--|--|
| **Story** | `integration_deferred` enqueue; merge after MQ CI only |
| **Assumptions** | A11 (waives A1 at metadata level) |
| **Fixture** | `integration_only_in_mq` |

### `batch_size_five_drains_seven` ✅

| | |
|--|--|
| **Story** | `max_batch_size = 5`, seven PRs → `[1..5]` then flush `[6,7]` |
| **Fixture** | `batch_size_five_drains_seven` |

---

## Suggested implementation order

```mermaid
flowchart LR
  solo_happy_path --> two_pr_batch_happy_path
  solo_happy_path --> formation_flush_partial_batch
  two_pr_batch_happy_path --> multi_pr_unknown_failure_evict_all
  two_pr_interaction --> interaction_head_solo_also_fails
  solo_happy_path --> solo_batch_ci_fail
  solo_happy_path --> manual_dequeue_pending
  two_pr_batch_happy_path --> target_branch_advanced_invalidates_testing_batch
  target_branch_advanced --> merge_then_drain_queue
```

1. `solo_happy_path`
2. `two_pr_batch_happy_path`
3. `formation_flush_partial_batch`
4. `multi_pr_unknown_failure_evict_all`
5. `solo_batch_ci_fail`
6. `manual_dequeue_pending`
7. `target_branch_advanced_invalidates_testing_batch` (define A7 behavior in fixture first)
8. `merge_failed_on_land` / `interaction_head_solo_also_fails`

---

## Fixture template (copy per scenario)

```
tests/fixtures/engine/<id>/
  README.md          # story, assumptions, open questions
  scenario.toml      # steps + [expect]
```

`scenario.toml` conventions match `two_pr_interaction`: `[[step]]` events, `[expect] pr_N = "merged"|"evicted"|"pending"|...`.

Extend harness when needed:

- `expect.commands` (ordered `EngineCommand` names)
- `expect.batches` (final batch statuses)
- `flush_batch_formation` step (already supported)