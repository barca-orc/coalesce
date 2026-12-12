# Engine core state machine — completion status

Last verified: `cargo test -p coalesce-engine` (unit, fixtures, durability, fuzz gates).

## Catalog coverage

- **56 / 56** engine-owned `scenario.toml` fixtures pass (`all_engine_fixtures`).
- Case tracker: [`docs/case-coverage.md`](case-coverage.md).

## Correctness gates

| Invariant area | Evidence |
|----------------|----------|
| Batch formation / flush / min size | Fixtures + unit tests |
| Parallel speculative base / land order | `parallel_*` unit tests + fuzz regression seeds |
| Bisect (session, foreign, drain) | `bisect_*` fixtures + fuzz seeds 118, 745 |
| Failure attribution (parallel base defer) | Seed 30 regression + `parallel_stack_failure_defers_until_base_batch_verdict` |
| Red base (no wrongful evict) | `base_branch_red_*` fixtures |
| Durability / replay | `all_engine_fixtures_replay_from_midpoint` + `durability_replay` |
| Property fuzz (critical) | `fuzz_smoke_sample` (0 violations, seeds 1..200), `fuzz_hardening_gate_3000` (≥80% pass) |

## Known non-engine scope (not gaps in core)

- Adapter land/tree ordering vs fuzz simulator (`!= branch+landing` filtered in tests).
- Monorepo zip blame cases 26–27, 30, 33, 35–36, 39–41 **parser** paths — engine scheduling is covered; log attribution is not.
- GitHub/Depot I/O — `coalesce-effects` / connectors.

## “No known correctness gaps”

Within **engine-owned** merge-queue scheduling (enqueue → batch → CI → land → bisect → parallel), there are **no open fuzz regressions** on the seeds listed in `fuzz_regression_seeds_clean`, and **no failing fixtures**. New parallel/bisect interactions must add a fixture or fuzz seed before merge.