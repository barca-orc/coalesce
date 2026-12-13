# Sciemo integration (checklist D16–D18)

Operator-owned steps in the **Sciemo** repo; coalesce supplies the binary and configs.

## Shadow week (read-only)

1. Copy [`examples/sciemo-github.shadow.json`](../examples/sciemo-github.shadow.json) → Sciemo secrets/config.
2. Set `observe_batch_ref_prefix` to the **batch-queue** branch prefix your Depot runs use. For run-id/counter branch names (no PR suffix), set `observe_batch_ref_mode` to `merge_commit_prs` so PR lists come from merge commits on the batch branch.
3. Run coalesce on a schedule:

```bash
coalesce run \
  --state-dir /data/coalesce-shadow \
  --github-config /etc/coalesce/github.json \
  --depot-config /etc/coalesce/depot.json \
  --shadow \
  --failure-workspace /checkouts/workspace \
  --budget-secs 2100 \
  --poll-interval-secs 60
```

4. Compare journal scoreboard (`coalesce replay --state-dir …`) vs batch-queue metrics: `batch_outcome_decision`, `ci_retry_*`, `failure_attribution`, `run_loop_ticks`.

## Tokens (D17)

| Token | Scopes |
|-------|--------|
| GitHub | `contents:read`, `pull_requests:read`, `statuses:read` (shadow). Live adds `pull_requests:write`, `statuses:write`. |
| Depot | Read runs + job logs; shadow needs no dispatch if observing queue branches. `--shadow-simulate` needs dispatch on **coalesce/** refs only. |

## Cutover (D18)

1. Ship pinned coalesce binary (releases remain separate).
2. Disable **batch-queue.yml** write steps in one MR; enable coalesce `--write-mode` live in the same MR.
3. Revert MR restores batch-queue; never run both writers on the same PRs.

## Fixture names (D19)

See [`fixture-public-names.md`](fixture-public-names.md). Rename before public launch if desired.