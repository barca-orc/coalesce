# Production readiness checklist (engine ready at `a93cbb9`)

The **engine** is ready for merge-queue semantics. Remaining work is in the **runner**, **connectors**, and **Sciemo** operations.

## A. Run on our repo at all (coalesce repo)

| # | Item | Status |
|---|------|--------|
| A1 | **Prove Depot against the real API** — one live `pr-checks.yml` dispatch on a throwaway branch, poll, list jobs, fetch a log (mock-only today). | tooling done — operator runs `depot-smoke`; RPC covered in wiremock + contract tests |
| A2 | **Auto-merge arming** — our PRs use GitHub auto-merge, not a label (`armed_auto_merge` defaults off). | `examples/github.auto-merge.json`, `examples/sciemo-github.shadow.json` |
| A3 | **Tighten run matching** — exact batch ref + full SHA only (no substring ref, no empty-SHA list). | done |
| A4 | **State safe across jobs** — snapshot on a git ref with CAS, or workflow concurrency group documented as the rule. | documented — [`state-concurrency.md`](state-concurrency.md); per-disk CAS; git-ref remote not implemented |
| A5 | **Binary loop** — sync host → tick → wait until time budget (not one tick from a host file). | done — `coalesce run --budget-secs N --poll-interval-secs 30` (+ configs for live sync) |
| A6 | **Pinned binary** — tagged release + checksum (`docs/releases.md` only). | [`.github/workflows/release.yml`](../.github/workflows/release.yml) on `v*` tags |
| A7 | **Match queue writes** — `batch-queue / tested` status, rejection comment, disarm rejected PR (guard GitHub disarm failure — pz5qh3b47l). | done — commit status on land, best-effort disarm + comment on evict |

## B. Better than today (coalesce repo)

| # | Item | Status |
|---|------|--------|
| B8 | **Flake detection by re-dispatch** — retry failed jobs once on the same tree; pass ⇒ flake (not “retry” in job name). | done — `maybe_redispatch_for_flake`; journal `ci_retry_*`; `--flake-redispatch` (default true) |
| B9 | **Remove log “flaky” word match** — substring currently retries everyone. | done |
| B10 | **Red base from tip** — target tip suite or explicit run (not “develop” in job name); red-develop rule (SCI-6357). | in progress — `tip_failed_tests` on sync + `TargetBranchHealth` reconcile; blame `develop_failed`. Tune halt vs batch blame with prod replay. |
| B11 | **Restart mid-bisect on live connectors** — memory test exists; removes 35‑minute limit. | wiremock Depot restart test; live budget loop unproven in prod |
| B12 | **Extended fuzz 5%** — explain each seed or gate to zero. | documented residual ([`fuzz-extended-evidence.md`](fuzz-extended-evidence.md)); gate 95% |

## C. Prove before landing anything

| # | Item | Status |
|---|------|--------|
| C13 | **Real replay** — last week’s 51 rejections → reject / retry / defer per case (10 no-fix must not reject). | **12/12 CI gate** on batch-blame corpus + harness; import 51 prod trees when ready ([`failure-replay-corpus/README.md`](../tests/fixtures/failure-replay-corpus/README.md)) |
| C14 | **Shadow mode that advances** — dry-run cannot see suites; shadow branches or read queue batch branches. | `--shadow` + `observe_batch_ref_prefix`; `--shadow-simulate` for coalesce-only CI |
| C15 | **Shadow scoreboard** — week side-by-side: landed, wrong rejections, suites, time armed→landed. | extended `coalesce replay` journal tally (`run_loop_tick`, `ci_retry_*`, …) |

## D. Sciemo repo

| # | Item | Status |
|---|------|--------|
| D16 | **Shadow workflow** — scheduled Depot job + pinned binary (needs explicit approval). | runbook in [`sciemo-integration.md`](sciemo-integration.md) |
| D17 | **Tokens** — read-only GitHub + Depot (dispatch only if shadow suites). | scopes table in sciemo-integration |
| D18 | **Cutover / rollback** — one reversible PR; never two writers. | cutover steps in sciemo-integration |
| D19 | **Public fixture names** — rename five echoing names? (`docs/fixture-public-names.md`). | decision doc exists; rename optional |

## Recommended order

1. **A1–A3** — live Depot proof, auto-merge config, run matching.
2. **C13** — historical replay (no live writes; cheapest proof that B works).
3. **B8–B10** until replay passes.
4. **A4–A6**, **C14**, **D16** — shadow week infrastructure.
5. **A7**, **B11**, **D18** — before cutover.