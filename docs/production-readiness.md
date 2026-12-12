# Production readiness checklist (engine ready at `a93cbb9`)

The **engine** is ready for merge-queue semantics. Remaining work is in the **runner**, **connectors**, and **Sciemo** operations.

## A. Run on our repo at all (coalesce repo)

| # | Item | Status |
|---|------|--------|
| A1 | **Prove Depot against the real API** — one live `pr-checks.yml` dispatch on a throwaway branch, poll, list jobs, fetch a log (mock-only today). | in progress — `coalesce depot-smoke`, `depot_live_smoke` test |
| A2 | **Auto-merge arming** — our PRs use GitHub auto-merge, not a label (`armed_auto_merge` defaults off). | example config in `examples/github.auto-merge.json` |
| A3 | **Tighten run matching** — exact batch ref + full SHA only (no substring ref, no empty-SHA list). | done |
| A4 | **State safe across jobs** — snapshot on a git ref with CAS, or workflow concurrency group documented as the rule. | open |
| A5 | **Binary loop** — sync host → tick → wait until time budget (not one tick from a host file). | done — `coalesce run --budget-secs N --poll-interval-secs 30` (+ configs for live sync) |
| A6 | **Pinned binary** — tagged release + checksum (`docs/releases.md` only). | open |
| A7 | **Match queue writes** — `batch-queue / tested` status, rejection comment, disarm rejected PR (guard GitHub disarm failure — pz5qh3b47l). | open |

## B. Better than today (coalesce repo)

| # | Item | Status |
|---|------|--------|
| B8 | **Flake detection by re-dispatch** — retry failed jobs once on the same tree; pass ⇒ flake (not “retry” in job name). | done — `maybe_redispatch_for_flake`; journal `ci_retry_*`; `--flake-redispatch` (default true) |
| B9 | **Remove log “flaky” word match** — substring currently retries everyone. | done |
| B10 | **Red base from tip** — target tip suite or explicit run (not “develop” in job name); red-develop rule (SCI-6357). | in progress — `tip_failed_tests` on sync + `TargetBranchHealth` reconcile; blame `develop_failed`. Tune halt vs batch blame with prod replay. |
| B11 | **Restart mid-bisect on live connectors** — memory test exists; removes 35‑minute limit. | partial |
| B12 | **Extended fuzz 5%** — explain each seed or gate to zero. | open (~95% gate) |

## C. Prove before landing anything

| # | Item | Status |
|---|------|--------|
| C13 | **Real replay** — last week’s 51 rejections → reject / retry / defer per case (10 no-fix must not reject). | in progress — `coalesce replay --failure-corpus`; 12 anonymized cases pass; import prod corpus + `replay.json` `no_fix` |
| C14 | **Shadow mode that advances** — dry-run cannot see suites; shadow branches or read queue batch branches. | open |
| C15 | **Shadow scoreboard** — week side-by-side: landed, wrong rejections, suites, time armed→landed. | open |

## D. Sciemo repo

| # | Item | Status |
|---|------|--------|
| D16 | **Shadow workflow** — scheduled Depot job + pinned binary (needs explicit approval). | open |
| D17 | **Tokens** — read-only GitHub + Depot (dispatch only if shadow suites). | open |
| D18 | **Cutover / rollback** — one reversible PR; never two writers. | open |
| D19 | **Public fixture names** — rename five echoing names? (`docs/fixture-public-names.md`). | open |

## Recommended order

1. **A1–A3** — live Depot proof, auto-merge config, run matching.
2. **C13** — historical replay (no live writes; cheapest proof that B works).
3. **B8–B10** until replay passes.
4. **A4–A6**, **C14**, **D16** — shadow week infrastructure.
5. **A7**, **B11**, **D18** — before cutover.