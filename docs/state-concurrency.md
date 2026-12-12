# State durability across CI jobs (checklist A4)

## Single machine

`StateStore` uses a **file lock** plus **generation** in `snapshot.meta.json`. Concurrent ticks on the **same** state directory: the loser gets `StaleSnapshot` and should exit without overwriting.

## Multiple Depot jobs (required for production)

Each job must not restore an old tarball and save over a newer generation. Pick **one** rule:

### Option A — Workflow concurrency (recommended first)

One `coalesce run --budget-secs …` per repo at a time; state lives on a persistent volume or cache key.

```yaml
concurrency:
  group: coalesce-queue-${{ github.repository }}
  cancel-in-progress: false
```

Document the state path in the job (`COALESCE_STATE_DIR` or `--state-dir`).

### Option B — Shared state path

NFS, EFS, or a single GHA cache key so all jobs read/write the **same** directory. Still use generation CAS.

### Option C — Git-ref snapshot (future)

Push `snapshot.json` + generation to a dedicated ref with compare-and-swap. Not implemented yet; use A or B until then.

## Operator checklist

- [ ] Exactly one writer for `snapshot.meta.json` generation at a time
- [ ] Failed job does not upload an older generation over a newer one
- [ ] `run_loop_tick` journal lines match expected tick rate