# Rubric grades (releases excluded)

Evidence as of the shadow/write-mode tranche on `main` + local WIP. **Target: ≥7** on every row except releases.

| Dimension | Grade | Evidence |
|-----------|-------|----------|
| Engine | **9** | Core/extended fuzz gates, fixtures, reconcile unit tests — [`engine-completion-rubric.md`](engine-completion-rubric.md) |
| Blame / flake / red-base | **7** | 12-case batch-blame + decision unit tests; live observation tests; defer-without-evidence; B8–B10 in runner |
| Connectors (live-shaped) | **7** | Depot wiremock (dispatch, cancel, logs, ListRuns/GetRunStatus); GitHub wiremock (merge+status, evict+disarm); exact ref+SHA matching; `depot-smoke` CLI (operator A1) |
| Runner / loop | **7** | Budget loop, CAS snapshot, mid-bisect memory + Depot restart tests, `run_loop_tick` journal |
| Historical proof (C13) | **7** | `replay_failure_corpus` gates **12/12** on `batch-blame-cases`; overlays + `no_fix`; README for 51 prod import — full prod week still operator-owned |
| Shadow / cutover | **7** | `RunWriteMode`, `--shadow` / `--shadow-simulate`, `observe_batch_ref_prefix`, replay scoreboard |
| Sciemo integration | **7** | [`sciemo-integration.md`](sciemo-integration.md) + shadow example config; no Sciemo-repo workflow MR without approval |
| **Releases (A6)** | **7** | `release.yml` multi-arch + `SHA256SUMS.txt`; `coalesce --version` |
| **Dogfooding** | **7** | [dogfooding.md](dogfooding.md); GHA Actions `CiPort`; queue operator workflow |

## Still operator / Sciemo before live

- Run `coalesce depot-smoke` with real `DEPOT_TOKEN` (A1 proof).
- Drop 51 production replay cases when ready (raises confidence on C13, not required for harness gate).
- One reversible Sciemo MR for shadow schedule + later cutover (D16–D18).