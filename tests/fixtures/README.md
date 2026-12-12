# Test fixtures

Each subdirectory is a miniature repo layout used to validate parsers and (later) end-to-end queue scenarios.

## Planned layout

```
tests/fixtures/
  simple-rust-lib/
    Cargo.toml
    src/lib.rs
    expected/graph.json
  py-monorepo/
    pyproject.toml
    packages/a/...
    expected/graph.json
  ts-pnpm/
    package.json
    pnpm-workspace.yaml
    apps/web/...
    expected/graph.json
```

## manifest.toml (planned)

```toml
[fixture]
name = "simple-rust-lib"
languages = ["rust"]

[engine]
# Optional scripted EngineEvent sequences and expected snapshots
```

Engine scenarios live under `engine/<name>/scenario.toml` and are executed by
`coalesce-engine` integration tests (`tests/engine_fixtures.rs`). Each scenario is
also replayed from a mid-scenario JSON snapshot (`all_engine_fixtures_replay_from_midpoint`).
See [`docs/engine-durability.md`](../../docs/engine-durability.md).

**Catalog:** prioritized cases and assumptions are in
[`docs/engine-scenarios.md`](../../docs/engine-scenarios.md).

Add parser / monorepo cases as siblings when ready.