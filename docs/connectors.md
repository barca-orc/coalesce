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

- **`GitHubConnector`** — `VcsPort`, `PullRequestPort`, `NotifyPort`; REST for tip, armed PRs, batch refs, merge, comments. Actions `CiPort` still TBD.
- **`DepotConnector`** — dispatches `pr-checks.yml` via GitHub Actions API, polls run + per-job results, cancel, logs (`DEPOT_TOKEN` / `GITHUB_TOKEN`).
- **`MemoryConnector`** — all of the above for tests and simulators.

The runner binary should construct connectors from config and pass them to `CommandDispatcher` (extended in a follow-up to use `CiLogPort` on `RunCi` when attribution is enabled).

## Suggested wiring

```text
Webhook → EngineEvent
Engine Command::RunCi → CiPort::trigger_batch → CiPort::poll
       → (on fail) CiLogPort::fetch_run_log
       → blame/import closure (parser graph, already in memory)
       → build_failure_attribution → BatchCiFailed { culprit_belief, failure_evidence }
```

PR diffs for blame: `PullRequestPort::changed_files` per queued PR, never inside `coalesce-blame` itself.