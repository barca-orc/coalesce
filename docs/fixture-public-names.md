# Fixture and CLI public names (backlog #15)

Stable names operators and docs should use (no crate-internal module paths in user-facing text).

| Surface | Name | Notes |
|---------|------|--------|
| CLI binary | `coalesce` | From `coalesce-runner` |
| Run one host tick | `coalesce run --state-dir .coalesce` | With `--github-config` + `--depot-config`, auto-syncs `host.json` and can classify live failures (`--failure-workspace`) even in `--dry-run` |
| Host sync | `coalesce sync-host --github-config … [--depot-config …]` | Depot fills `batch_runs` via `ListRuns` / `GetRunStatus` on batch branch refs |
| Journal replay | `coalesce replay --state-dir .coalesce` | Tallies prior `coalesce run` journal lines (not full event re-simulation yet) |
| On-disk state | `.coalesce/snapshot.json`, `.coalesce/journal.jsonl`, `.coalesce/host.json` | |
| Batch blame cases | `tests/fixtures/batch-blame-cases/cases/<id>/` | `case.json` + tree + `answer.json` oracle |
| Engine scenarios | `tests/fixtures/engine/<slug>/scenario.toml` | Catalog rows in `docs/case-coverage.md` |
| Failure fixture flag | `--failure-fixture <case-dir>` | Offline replay of a blame case on reconcile `BatchCiFailed` |

When adding fixtures, prefer **kebab-case slugs** that match catalog titles (`pending_failure_depth_delays_bisect`, `bisect_skewed_belief_probes_pr3`).

## Public-repo fixture names (item 15 — rename decision)

The twelve batch-blame case directories use **generic** kebab slugs (`01-signature-change`, `02-manifest-missing-entry`, `03-stale-ratchet-baseline`, `04-doc-table-drift`, `05-stale-pin-list`, …). They describe failure *shapes*, not a specific product or repo. None of the directory names mirror a private monorepo module path.

If you previously had **five** fixtures that echoed internal service or package names, they are not present under `cases/` today as distinct titles — only the numbered generic slugs above. **No rename is required for open-source publish** unless you reintroduce org-specific paths inside `case.json` / tree file paths; keep those generic in any public fork.