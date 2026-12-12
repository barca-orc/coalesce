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

Log parsing never lives in connectors: fetch text via `CiLogPort`, then call `coalesce_parser::digest_ci_log` / `coalesce_blame::log_odds_from_signals`.

## Pure attribution assembly

`coalesce_effects::build_failure_attribution` takes **already-resolved** inputs:

- suspect PR ids, `file_owner` map, import-implicated PRs, `RawCiLog`

It returns a posterior `CulpritBelief` and `LogOddsEvidence` suitable for `EngineEvent::BatchCiFailed`.

`ci_failure_events` orchestrates poll + log fetch + `build_failure_attribution` when you pass an optional `BatchFailureContext`.

## Connector crates

- **`GitHubConnector`** — `VcsPort`, `PullRequestPort`, `NotifyPort`; REST for tip, batch refs, merge (with optional tested `sha`), comments. Armed queue: `armed_label` and/or `armed_auto_merge` (GitHub auto-merge enabled). `coalesce sync-host` writes `HostReconcileView` to `.coalesce/host.json` (pass `--depot-config` to fill `batch_runs` from journal `ci_run_started` + Depot poll).
- **`DepotConnector`** — Depot Connect API (`https://api.depot.dev`, `depot.ci.v1.CIService`): `DispatchWorkflow`, run poll, per-job results, cancel, job logs. Matches `depot ci dispatch` on `.depot/workflows/…`, not GitHub Actions workflow dispatch.
- **`MemoryConnector`** — all of the above for tests and simulators.

`coalesce run` constructs a `CommandDispatcher` when `--dry-run=false` and both `--github-config` and `--depot-config` are set: reconcile events still drive the engine; emitted commands run as StartBatch → Depot CI → land (merge includes tested `sha`). Use `--sync-host` and omit `--host` to read `.coalesce/host.json`. Production failures: pass `--failure-workspace` (repo checkout at batch revision) so Depot job rows + logs build a live `BatchBlameCase` via GitHub changed-files.

## Suggested wiring

```text
Webhook → EngineEvent
Engine Command::RunCi → CiPort::trigger_batch → CiPort::poll
       → (on fail) CiLogPort::fetch_run_log
       → blame/import closure (parser graph, already in memory)
       → build_failure_attribution → BatchCiFailed { culprit_belief, failure_evidence }
```

PR diffs for blame: `PullRequestPort::changed_files` per queued PR, never inside `coalesce-blame` itself.