# Fixture and CLI public names (backlog #15)

Stable names operators and docs should use (no crate-internal module paths in user-facing text).

| Surface | Name | Notes |
|---------|------|--------|
| CLI binary | `coalesce` | From `coalesce-runner` |
| Run one host tick | `coalesce run --host <path> --state-dir .coalesce` | Default `--dry-run` |
| Journal replay | `coalesce replay --state-dir .coalesce` | Reads `journal.jsonl` |
| On-disk state | `.coalesce/snapshot.json`, `.coalesce/journal.jsonl` | Host view path is arbitrary |
| Batch blame cases | `tests/fixtures/batch-blame-cases/cases/<id>/` | `case.json` + tree + `answer.json` oracle |
| Engine scenarios | `tests/fixtures/engine/<slug>/scenario.toml` | Catalog rows in `docs/case-coverage.md` |
| Failure fixture flag | `--failure-fixture <case-dir>` | Drives classify → blame → decide on reconcile `BatchCiFailed` |

When adding fixtures, prefer **kebab-case slugs** that match catalog titles (`pending_failure_depth_delays_bisect`, `bisect_skewed_belief_probes_pr3`).