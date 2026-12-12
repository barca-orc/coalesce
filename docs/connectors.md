# Connectors

Host I/O stays at the edge. The engine, attribution crate, blame crate, and parsers are pure; [`coalesce-effects`](../crates/coalesce-effects/) defines **ports**; [`coalesce-connectors`](../crates/coalesce-connectors/) supplies implementations.

## Ports (effects)

| Port | Responsibility |
|------|----------------|
| `VcsPort` | Speculative merge refs, land PRs, head SHAs |
| `CiPort` | Trigger batch CI, poll until complete |
| `CiLogPort` | Download stdout/stderr for a run or batch |
| `PullRequestPort` | Changed paths on the PR branch (compare API) |
| `NotifyPort` | User-visible queue messages |

Log parsing never lives in connectors: fetch text via `CiLogPort`, then call `coalesce_parser::digest_ci_log` / `coalesce_blame::log_odds_from_signals`. With `--failure-workspace`, the runner builds `culprit_belief` via `build_failure_attribution` (imports + log + changed-files owners) on `BatchCiFailed` before `engine.step`, and journals `failure_attribution`.

## Pure attribution assembly

`coalesce_effects::build_failure_attribution` takes **already-resolved** inputs:

- suspect PR ids, `file_owner` map, import-implicated PRs, `RawCiLog`

It returns a posterior `CulpritBelief` and `LogOddsEvidence` suitable for `EngineEvent::BatchCiFailed`.

`ci_failure_events` orchestrates poll + log fetch + `build_failure_attribution` when you pass an optional `BatchFailureContext`.

## Connector crates

- **`GitHubConnector`** — `VcsPort`, `PullRequestPort`, `NotifyPort`; REST for tip, batch refs, merge (with optional tested `sha`), comments. Armed queue: `armed_label` and/or `armed_auto_merge` (GitHub auto-merge enabled). `coalesce sync-host` writes `HostReconcileView` to `.coalesce/host.json` (pass `--depot-config` to fill `batch_runs` from journal `ci_run_started` + Depot poll).
- **`DepotConnector`** — Depot Connect API (`https://api.depot.dev`, `depot.ci.v1.CIService`): `DispatchWorkflow`, run poll, per-job results, cancel, job logs. Matches `depot ci dispatch` on `.depot/workflows/…`, not GitHub Actions workflow dispatch.
- **`MemoryConnector`** — all of the above for tests and simulators.

`coalesce sync-host` also sets **`merged_pull_requests`** by probing GitHub for PRs in `land_merge_pending` / `ReadyToLand` that are already merged into the target branch.

`coalesce sync-host --depot-config …` loads the engine snapshot and, for each forming/testing batch, calls Depot **`ListRuns`** (match `refs/heads/<batch_ref_prefix><id>` or commit SHA) then **`GetRunStatus`** to populate `host.json` `batch_runs[].suite` and `depot_run_id`. Reconcile can then emit `BatchCiPassed` / `BatchCiFailed` from live CI.

`coalesce run` auto-syncs host when both configs are set. It constructs a `CommandDispatcher` when `--dry-run=false`: reconcile events still drive the engine; emitted commands run as StartBatch → Depot CI → land (merge includes tested `sha`). Use `--sync-host` and omit `--host` to read `.coalesce/host.json`. Production failures: pass `--failure-workspace` (repo checkout at batch revision) so Depot job rows + logs build a live `BatchBlameCase` via GitHub changed-files.

## Suggested wiring

```text
Webhook → EngineEvent
Engine Command::RunCi → CiPort::trigger_batch → CiPort::poll
       → (on fail) CiLogPort::fetch_run_log
       → blame/import closure (parser graph, already in memory)
       → build_failure_attribution → BatchCiFailed { culprit_belief, failure_evidence }
```

PR diffs for blame: `PullRequestPort::changed_files` per queued PR, never inside `coalesce-blame` itself.