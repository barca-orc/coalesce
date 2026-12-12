# Architecture

Coalesce splits merge-queue concerns into three layers. **Only the runner binary** (or your service binary) links everything together.

## 1. Engine (`coalesce-engine`)

- **No** `async`, **no** HTTP, **no** filesystem.
- State: `EngineSnapshot` (queue items, batches, config).
- Input: `EngineEvent` (enqueue, CI results, merge results, …).
- Output: `StepResult { snapshot, commands }` where `EngineCommand` tells the effect layer what to do next.

This is the right place for property tests and golden JSON snapshots.

## 2. Effects (`coalesce-effects`)

- Traits describe host capabilities:
  - `VcsPort` — create speculative merges, merge PRs
  - `CiPort` — trigger and poll CI for a batch revision
  - `NotifyPort` — user-visible queue updates
- `CommandDispatcher` maps `EngineCommand` → `Future< Vec<EngineEvent> >`.

Concrete host code lives in **`coalesce-connectors`** (modules today: `github`, `depot`, `memory`).
See [connectors.md](./connectors.md). Each adapter depends on `coalesce-effects`, **not** on parsers.

## 3. Parsers (`coalesce-parser` + `coalesce-parser-*`)

- Build a `DependencyGraph`: test targets, edges, file → target mapping.
- `ParserRegistry` merges graphs from all registered languages.
- CI adapters may accept a subset of `TargetId`s when triggering workflows.

Parsers **must not** call Git or CI APIs.

## Suggested data flow (production)

1. Webhook: PR labeled / queued → `EngineEvent::Enqueue`
2. Engine emits `StartBatch` → VCS creates merge ref → `BatchRevisionReady`
3. Parser computes affected targets for the PR diff → CI runs filtered suite
4. CI outcome → `BatchCiPassed` / `BatchCiFailed`
5. On pass → `LandTestedRevision` (tested revision + batch) → `MergeSucceeded` per PR

## Versioning

Workspace crates share a single semver until we publish to crates.io; then `coalesce-engine` and `coalesce-parser` will be stable public APIs, with adapters versioned independently.