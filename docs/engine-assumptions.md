# Merge-queue engine — modeling assumptions

These are **explicit** choices so we do not accidentally bake in false premises. Fixtures and policies should cite which assumptions they rely on.

## A1 — Pre-queue CI (per-PR)

**Assumption:** A PR is eligible for the merge queue only after it has passed **its own** required checks on its head commit (PR-level CI).

**Reality:** Many teams run only lint/unit on PRs and defer integration/e2e to the queue. If we adopt A1 literally, the engine never sees PRs that failed pre-queue tests.

**Engine impact:** None today — `Enqueue` does not model pre-queue gating. Callers should filter before enqueue, or we add a future `EnqueuePolicy` / `PrerequisiteChecks` port.

## A2 — Batch CI is the integration gate

**Assumption:** CI on the **speculative combined revision** (`develop + PR₁ + … + PRₙ`) is where cross-PR / integration failures appear.

**Reality:** If integration tests only run post-merge, batch CI might be green while production breaks later.

**Engine impact:** `BatchCiPassed` / `BatchCiFailed` are the only CI outcomes modeled. Richer check matrices belong in the CI adapter, not the engine.

## A3 — Interaction failures vs single-PR faults

A combined failure, including `CiFailureKind::Interaction`, starts isolation in the default queue. A CI-based rejection requires a failed solo batch and target confirmation.

## A4 — Interaction probes and holds

If smaller probes all pass and the full retest fails, the queue tries up to six pairs. It holds a failing pair and re-tests the other PRs. If the sampled pairs pass, it holds the full group. The hold sends one queue comment. A new PR head makes that PR eligible for fresh testing.

## A5 — Batch formation

**Assumption:** While a batch is `Forming`, newly enqueued PRs join it until `max_batch_size` is reached, then `StartBatch` fires. Partial batches need an explicit `FlushBatchFormation` event (or future timeout policy).

**Reality:** Some queues use time windows or strict “one PR at a time” formation.

**Engine impact:** Documented on `EngineEvent::FlushBatchFormation`.

## A6 — Queue ordering & priority

**Assumption:** Among `Pending` PRs, higher `priority` on `Enqueue` is batched before lower (hotfix lane). Equal priority is FIFO.

**Reality:** Some systems use strict FIFO only.

**Engine impact:** `Enqueue { priority }` (default `0`).

## A9 — Stacked PRs (`depends_on`)

**Assumption:** A PR may declare `depends_on` other queued PRs (Zuul-style). Dependents batch only after dependencies are merged or in the same forming batch. Evicting a dependency evicts the whole dependent chain.

**Reality:** Cross-repo dependencies may enqueue out of order; cycles should be refused at enqueue time.

**Engine impact:** `QueueItem.depends_on`, `WaitingForDependencies`, cycle validation on `Enqueue`.

## A11 — Integration-only in merge queue

**Assumption:** `integration_deferred` on enqueue records that PR-level CI was skipped; the engine does not block enqueue — integration is expected on batch CI only.

**Reality:** Branch protection may forbid this; adapter enforces before `Enqueue`.

**Engine impact:** Metadata on `QueueItem` only (no separate gating).

## A7 — Target branch moves

**Assumption:** When the target branch advances, any batch in **`Testing`** is stale. Affected PRs return to **`Pending`** and are re-batched on the new base via normal formation (not evicted).

**Reality:** Some systems evict on base bump; others auto-rebase in place.

**Engine impact:** `TargetBranchAdvanced` marks testing batches `Failed` with reason `target branch advanced` and resets queue items to `Pending`. `Forming` batches are unchanged until we add a fixture that requires otherwise.

## A8 — Unknown multi-PR failures → score-driven attribution (default)

**Assumption:** When CI reports `CiFailureKind::Unknown` on a batch with 2+ PRs, **exactly one** PR is “bad” and solo tests are reliable (see **A8′** for skewed beliefs). With **no scores or evidence**, the posterior is **uniform** and the next probe is a **binary split** (left half / right half) — same indices as the legacy `bisect_split`.

**Reality:** A shared failure can come from multiple bad PRs, an interaction, or intermittent CI. Probe results determine which PRs can be tested independently.

**Engine impact:** `CulpritBelief` and `EngineConfig::attribution` influence probe order. With `solo_unknown_tip_validation` enabled, a solo failure emits `RunTipChecks` before the engine can evict it. Interaction holds use `BisectHeld`.

## A8′ — Bayesian updates from probes and evidence

**Assumption:** Probe pass/fail under `CulpritSupport::Solo` updates posterior mass (pass zeros probe members; fail concentrates on probe members). Log-odds evidence from failed tests × changed files is applied before the first plan.

**Reality:** Likelihoods are adapter-specific; wrong evidence can starve the true culprit. Uniform prior + no evidence reproduces A8 binary bisect (`bisect_unknown_finds_bad_pr`).

## A9 — Transient (flake) CI

**Assumption:** `CiFailureKind::Transient` may be retried up to `max_ci_attempts` on the **same** batch revision before escalating to `Unknown`.

**Reality:** Retrying without a backoff policy can hammer CI; classification is adapter-specific.

**Engine impact:** `EngineConfig::max_ci_attempts` (default `1` = no retry unless configured).

## A11 — N-way interaction after bisect

**Assumption:** If every bisect probe passes but the original 3+ PR batch failed, no solo culprit exists. The engine runs one **full batch retest**; if that still fails, **evict all** PRs from the session.

**Engine impact:** `BisectSession`, `maybe_launch_nway_full_retest`, `three_pr_only_fails_together` fixture.

## A12 — Pending failure depth

**Assumption:** When `pending_failure_depth > 0`, unknown multi-PR failures enter `PendingFailure` until `N` successor batches finish testing, then bisect proceeds. Successor batches that include held PRs can clear the hold (optimistic evidence).

**Engine impact:** `EngineConfig::pending_failure_depth`, `PendingFailure` queue status.

## A13 — Bisect pass cache

**Assumption:** A PR subset that already passed CI during bisect need not be started again if the scheduler revisits the same subset.

**Engine impact:** `BisectState::pass_cache`, short-circuit in `start_probe_batch`.

## A14 — Tested tree equals landed tree (catalog #25)

**Assumption:** CI passes on a concrete speculative revision (`BatchStatus::Testing { revision }`). Landing applies **that** revision (`LandTestedRevision { batch, revision, pull_requests }`), not an opportunistic per-PR merge.

**Reality:** Host VCS must merge/squash in a way that preserves the tested tree; adapters implement `LandSpec` / land port behavior.

**Engine impact:** `EngineCommand::StartBatch { base_revision, .. }` names the branch tip hosts must build on; `adapter_may_execute` and `EngineSnapshot::land_blocks_speculative_tree` enforce deferral while `land_merge_pending` is non-empty; the engine does not emit `StartBatch` until lands are acked. `land_dispatched` on batches; land **ordering** uses batch **members** only; parallel trees via **`Batch::speculative_base`**; CI failure **defers blaming tail members** while a speculative-base PR is still **`Testing`** on its owner batch; unrelated parallel bisects use **`foreign_bisect_segments`**; eviction invalidates dependent stacks; CI on stacks with evicted PRs aborts; bisect idle drain respects **`session_bisect_in_flight`**. Fuzz: `tests/fuzz_simulator.rs` — smoke/regression require **zero** critical violations; only `land batch … != branch+landing` is simulator adapter noise (not `tree contains evicted PR`).

## A15 — Host reconcile (shadow cold start)

**Assumption:** The runner may restart with **no** in-memory engine, or with a **stale** snapshot, while the host still knows: target **branch tip**, **armed** queue PRs, speculative **batch branches** (revision + suite outcome), and which PRs are **already merged** on the branch.

**Engine impact:** Pure planner `reconcile_to_events` in `coalesce_engine::reconcile` returns an ordered `ReconcilePlan` of `EngineEvent`s (tip advance → enqueue missing → `MergeSucceeded` for host-merged land acks → `BatchRevisionReady` / CI pass-fail). Adapters replay through `Engine::step`; no I/O in the planner.

## A10 — Dequeue while in batch

**Forming:** PR is removed from the forming batch (`detach_from_forming_batch`); empty forming batches are dropped.

**Testing (cancel-batch policy):** Dequeuing one PR fails the batch; other PRs in that batch return to `Pending`; dequeued PR is evicted (see A10).