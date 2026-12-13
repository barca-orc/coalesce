# Audit feedback vs `main` (0.0.11)

Crosswalk for the sciemo unified audit (43 items at `13d3e75` / 0.0.10). **Do not** commit paths or content from `/Users/mukulram/.coalesce-private/failure-replay-corpus`. Public replay gate: `tests/fixtures/github-issue-replay` (11 anonymized cases, issues #1–#9, #10 tracking).

Release: **v0.0.11** (`905d623` squash on main). See [CHANGELOG.md](../CHANGELOG.md).

## Synthetic 11-case replay (was 0/11 at 13d3e75)

| Case theme | Issues | 0.0.11 |
| --- | --- | --- |
| Chance import / flake no-fix | #1 | retry, no reject |
| Red target, mixed links | #2 | defer, no reject |
| Flake + tip passed, no import | #3 | retry (solo-on-tip + flake only) |
| Folder read, no import | #4 | log stem blame |
| Log paths under `setup.cfg` | #5, audit #7 | roots + normalize |
| Licence scan, log path | #6, audit #43 | `log_blame` path tokens |
| Parametrize name mismatch | #7, audit #42 | `test_id` + solo without import only on flake |
| Tip skipped | #8, audit #4/#20 | solo when tip unknown (replay) |
| Rename / delete / multi-commit git | #9–#11, audit #19/#39 | materialize + `import_targets_including_missing` |

CI: `github_issues_replay_corpus_matches_answers`.

## Fix-first list (audit) — writer / shadow

| Item | Summary | 0.0.11 |
| --- | --- | --- |
| 28 | Stale target: two passed batches on old base land untested | `tested_base_revision`, invalidate passed on tip move, land dispatch check |
| 29 | Depot 502 / deferred command dropped | `command_deferred` journal + replay drain; Depot RPC retry |
| 30 | Merge error evicts healthy PR | re-read merged state, recoverable merge, no blind evict |
| 31 | Heads saved after speculative merge | `batch_pr_heads` at StartBatch / snapshot before merge |
| 3, 36 | Shadow scores wrong queue / wrong PR set | `merge_commit_prs`, exact batch reconcile, `shadow_depot_run_scored` |
| 6, 26, 27, 38 | Wrong reject / flake / bisect | partial: replay rules + flake logs; **live** eviction timing not fully re-audited on mock |

## Still open or partial (needs re-run vs current `main`)

- **Private 48-case corpus** — not in repo; anonymized 11/11 only on public fixtures. Full blame pass rates unknown until rerun on private data.
- **#43 / item 43** — log + bisect **simulation** in replay; full bisect replay scoring not end-to-end in engine journal replay.
- **#8 live** — explicit “run target branch” outcome in production (replay simulates skipped tip for scoring).
- **#18** — `deferred_cases` metric vs engine-deferred no-fix cases.
- **#9** — replay speed (~17s/case).
- **#11, #32, #37, #38** — conflicting PR loop, disarm-before-merge, merged-PR-in-batch, flake stuck ReadyToMerge.
- **#41** — refuse delete of foreign batch branch prefix.
- **GraphQL** disarm errors in 200 body (#13), **timeouts** on HTTP clients (#16).
- **Item 34** — halt queue only when same test red on target and batch.

Re-read the coordinator scratchpad after their `main` HEAD refresh for updated line-level status.