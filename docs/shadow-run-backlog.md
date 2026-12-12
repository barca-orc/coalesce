# Shadow-run backlog (ordered)

Progress: push **one item at a time** to `main`.

| # | Item | Status |
|---|------|--------|
| 1 | Fix double landing (seed 383); harness PR land check + adapter fixture | done |
| 2 | 3k gate zero failures; honest status docs | done (`fuzz_hardening_gate_3000` asserts 0/6000) |
| 3 | Widen random-order fuzz events | done (harness bounded; extended regression 485/745) |
| 4 | Reconcile entry point (host view → events) | done |
| 5 | Land-before-tree in types | done |
| 6 | Failure classifier (base / flake / real) | done |
| 7 | Blame → probe order | done |
| 8 | 12-case tests assert decision | done |
| 9 | GitHub connector | done (REST: tip, armed PRs, batch ref, merge, comment, changed files; Actions CI TBD) |
| 10 | Depot connector | done (`pr-checks.yml` dispatch, poll, jobs, cancel, logs) |
| 11 | `coalesce run` binary + state store | done (`run`, `StateStore`, journal, dry-run; reconcile → classify → blame → decide on `BatchCiFailed` + `--failure-fixture`) |
| 12 | Replay scoreboard command | done (`coalesce replay --state-dir`, `replay::scoreboard_from_store`) |
| 13 | Tagged release builds + checksums | done ([`docs/releases.md`](releases.md) workflow; add `.github/workflows/release.yml` on GitHub) |
| 14 | E2E restart mid-bisect (memory connector) | done (`memory_dispatch_e2e`, `mid_bisect_memory_restart`; `drain_memory_command_queue`) |
| 15 | Fixture echoing names decision | done (`docs/fixture-public-names.md`) |