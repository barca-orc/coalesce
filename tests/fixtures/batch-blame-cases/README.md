# Batch blame cases

Twelve small batches for testing logic that finds which pull request broke a batch. Each is a
simplified, anonymized copy of a failure mode from the batch queue's own rejections. Names, code
and numbers are invented.

## Layout

```
cases/<id>/base/         the target branch's tip
cases/<id>/prs/<n>/      the files pull request n adds or replaces, as whole files
cases/<id>/case.json     the input: arming order, changed files, what failed
cases/<id>/answer.json   the key
ANSWERS.md               every key in one table
```

To build a tree, copy `base/`, then copy each pull request's folder over it in arming order. No
two pull requests in a case change the same file, and none deletes one.

## case.json

- `arming_order`: the batch, oldest armed first.
- `observed.develop_failed`: what fails on the tip alone.
- `observed.batch_failed`: what failed on the tip plus the whole batch.
- `observed.solo_on_tip_failed`: pull requests that fail alone on the tip. Every other one passes
  alone. Each one passed its own checks before it was queued, on the base it had then.
- `observed.deterministic: false` (case 08): the failure is given and does not reproduce.
- `observed.batch_env` (case 10): set these variables to stand for the batch runner.
- `observed.run` (case 12): the job is this command, not plain pytest.
- `observed.legs`, `legs_run_on_pr` (case 11): which tests each leg runs, and which legs each
  pull request's own checks ran.

Python failures are pytest node IDs. TypeScript failures are test file paths.

## answer.json

- `failures[].cause`: `pr_pair`, `stale_base`, `develop_red`, `flake`, `own_failure` or
  `leg_not_run_on_pr`.
- `failures[].implicated_by_imports`: pull requests that changed a file in the failed test's
  import closure on the batch tree, the test file included.
- `failures[].invisible_to_imports`: pull requests that are part of the cause but that imports
  cannot reach, with the file and the reason.
- `failures[].culprit_sets`: the smallest sets of pull requests that reproduce the failure on the
  tip.
- `reject`, `land`: the right outcome. In a pair the later-armed pull request is rejected.
- `retry`: retry the failed job and reject nobody.

## Running a tree

- Python: `python -m pytest --continue-on-collection-errors` from the tree root.
- TypeScript: `node --experimental-strip-types --test tests/<file>` from the tree root (Node 22.6
  or later). Imports carry the `.ts` extension so Node can run them.
- Case 12: `python ci/run_shards.py` from the tree root.

## What was checked

Every tree was run: the tip, each pull request alone, the whole batch, the batch without the
rejected pull requests, and each culprit set with and without each member. All matched the keys.
`implicated_by_imports` was worked out by hand and not checked by a program.

Production replay gaps and scoring notes: [`docs/replay-corpus-improvements.md`](../../../docs/replay-corpus-improvements.md).
