# Extended random-order fuzz — evidence status

**Do not treat extended fuzz as the same bar as core fuzz.** Core profile (`FuzzProfile::Core`, `fuzz_hardening_gate_3000`) asserts **zero** violations on 3k×2 seeds. Extended profile interleaves control-plane events; CI gate is **≥90%** pass on seeds 1..1000 × bad% 0/25 (`fuzz_extended_event_gate_1000`). Residual failures are still triaged (harness vs engine).

Measure locally:

```bash
cargo run -p coalesce-engine --release --example find_fuzz_fail -- extended 1 1000
```

## What extended fuzz is

- **Engine under test:** same pure `Engine::step` as core.
- **Harness:** synthetic random adapter that schedules enqueues, CI outcomes, lands, timeouts, target moves, freezes, dequeues, reorders, etc.
- **Violations:** stuck non-terminal PRs (for “good” outcomes), wrongful eviction of known-good PRs, duplicate lands/commands, land/tested skew, and (when applicable) `harness stopped before quiescence: …`.

## Hang fix (`f8d483d`) — harness, not engine deadlock

Regression **seed 745** previously appeared to hang in CI on `fuzz_extended_event_gate_1000`.

| Check | Result |
|-------|--------|
| `fuzz_extended_finish_meta(745, …)` after orphan **Timeout** cleanup | `stop: RandomPhaseDone`, **0** non-terminal PRs |
| Same seed before cleanup | `stop: NoEligibleSpinCap`, todo `["Timeout"]` with **0** non-terminal PRs (queue already terminal) |
| `fuzz_extended_perfect_drain_steps(745, …)` | `all_terminal=true` |

So the spin was **the test harness** retrying with nothing eligible (stale `Timeout` todo after CI finished), not the engine failing to make progress. Caps (`MAX_NO_ELIG_SPINS`, shorter extended `drain_to_quiescent`) only bound that spin; **`drop_stale_todos`** removes the underlying cause for this class.

A production host that never schedules impossible adapter work would not exhibit this loop. Unrelated risk remains: if the **engine** emits no commands while the queue is non-terminal, a naive host loop could stall — extended failures that survive `perfect_drain` are the right place to look for that.

**Probe locally:**

```bash
cargo run -p coalesce-engine --release --example fuzz_stall_probe -- 745 0
```

## Residual extended failures (~5%)

After land-order fix for misordered dependency waiters, stale-`Enq` drain unblocking, timeout eviction scoring, and reorder prioritization, pass rate on seeds 1..1000 × bad% 0/25 is roughly **~95%** (re-measure with `find_fuzz_fail`). CI gate is **≥90%**. Remaining failures still include roughly:

| Symptom | Role |
|---------|------|
| `stuck in ReadyToLand` | Often land/CI freeze not drained before flush (see seed 10); some seeds still open after `DrainIdle` |
| `harness stopped before quiescence: DrainIdle` | Drain round budget exhausted with non-terminal queue |
| `stuck in WaitingForDependencies` | `depends_on` edge while predecessor evicted or never lands |
| `stuck in PendingFailure` | Bisect probes not fully driven to verdict in extended profile |
| `good PR … evicted` | Residual paths without `innocents_may_evict` / `dequeued_prs` marking (e.g. red-base without force-push flag). **Excluded:** cascade `depends on evicted pull request …` (expected dependency eviction). |
| `PendingFailure` hold | Harness now front-prioritizes `Flush` / unfreeze while holds drain (`pending_failure_depth`); extra drain rounds when holds remain at end of random phase. |

**Core path + fixtures** remain the strictest proof (zero failures). Extended fuzz at **85%** is necessary but not sufficient for “no bugs under chaos” — investigate remaining seeds individually.

## CI gates

| Test | Meaning |
|------|---------|
| `fuzz_hardening_gate_3000` | Core: **0** failures |
| `fuzz_extended_event_gate_1000` | Extended: pass rate ≥ **90%** |
| `fuzz_extended_regression_seeds_clean` | Seeds **485**, **745**, **915** extended must be clean |
| `fuzz_extended_control_plane_event_coverage` | Extended generator emits required event kinds |