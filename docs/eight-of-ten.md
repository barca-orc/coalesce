# Eight-of-ten bar (merge queue product)

Target: **≥8/10** on every row in [dimension-grades.md](dimension-grades.md). **9/10** remains the engine rubric in [engine-completion-rubric.md](engine-completion-rubric.md).

## Automated gates (run locally or in CI)

```bash
chmod +x scripts/verify-eight-of-ten.sh
./scripts/verify-eight-of-ten.sh
```

CI [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs fmt, clippy, workspace tests, C13 harness tests, and core/extended fuzz gates on every push.

## Dimension checklist

| Dimension | 8/10 bar | Repo / operator evidence |
|-----------|----------|---------------------------|
| **Engine** | Core fuzz 0 failures; extended ≥95%; 56/56 fixtures | `fuzz_hardening_gate_3000`, `fuzz_extended_event_gate_1000`, `all_engine_fixtures` |
| **Blame / flake / red-base** | 12-case decision gate + replay rules unit tests | `batch_blame_fixtures`, `replay_outcome` tests; live path uses `decide_with_replay_rules` + `RunTipChecks` |
| **Connectors** | Wiremock contract + manual Depot smoke workflow | [depot-smoke.yml](../.github/workflows/depot-smoke.yml) after secrets set |
| **Runner / loop** | Budget loop + mid-bisect restart + failure pipeline journal | `run_budget`, `mid_bisect_*`, `replay_scoreboard` tests |
| **Historical proof (C13)** | Harness 12/12 green in CI; prod week optional uplift | `failure_replay_corpus` test; import prod trees to `tests/fixtures/failure-replay-corpus/cases` for 8→9 |
| **Shadow / cutover** | Scoreboard artifact every queue run; shadow week documented | Queue workflow uploads `scoreboard.json`; compare artifacts across days |
| **Dogfooding** | Green `CI` on `main`; queue cron + manual shadow/live | [merge-queue-on-coalesce.md](merge-queue-on-coalesce.md) |
| **Releases** | `chore(release): vX.Y.Z` → tag → multi-arch assets | [release-tag.yml](../.github/workflows/release-tag.yml) on `ubuntu-latest` |
| **DX** | One-page paths for local queue + Depot + no workflow scope | [run-without-workflow-scope.md](run-without-workflow-scope.md), [depot-barca-org.md](depot-barca-org.md) |

## Operator steps (not fully automatable)

1. **A1** — Actions → **Depot smoke** → Run workflow on `main` once after secrets exist.
2. **C13 prod** — Copy anonymized prod cases into `failure-replay-corpus`; `coalesce replay --failure-corpus …` must pass (`no_fix` rows).
3. **C15** — Run queue in `shadow` for one week; download scoreboard artifacts; record lands / false rejects / armed→land latency.
4. **Cutover** — Single writer on `main`; `live` only after shadow week looks acceptable.

## Grades (living)

See [dimension-grades.md](dimension-grades.md). Bump a row to **8** only when its column evidence is true in CI or the operator checklist above.