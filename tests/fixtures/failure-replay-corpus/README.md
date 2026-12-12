# Production failure replay corpus (checklist C13)

Feed last week’s batch rejections through the **same path** as live CI: observed failures + log → classify → import blame → decide. Compare to an answer key.

## Per-case layout

Either reuse a full [`batch-blame-cases`](../batch-blame-cases/) tree (`case.json`, `answer.json`, `base/`, `prs/`), or add a slim overlay:

```
cases/<id>/
  case.json          # BatchBlameCase (arming_order, prs, observed.*)
  answer.json        # expected reject, land, retry (+ failure analysis keys)
  replay.json        # optional: { "no_fix": true, "notes": "…" }
  log.txt            # optional: CI stdout (overrides `batch_failed` via log digest)
  observed_depot.json # optional: `{ "jobs": [...], "tip_failed_tests": [], "retry_passed": false }`
```

## Pass criteria

- Every case with `"no_fix": true` in `replay.json` must get **no reject** (outcome `retry` or `defer` is fine).
- All other cases must match `answer.json` `reject`, `land`, and `retry`.

## Run

```bash
cargo test -p coalesce-runner failure_replay_corpus
coalesce replay --failure-corpus tests/fixtures/batch-blame-cases/cases
```

Import the 51 production rows by copying anonymized trees here (or a private corpus path) and setting `no_fix` on the ten no-fix rejections.