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

Add your cases here; we will wire a `coalesce-fixtures` test runner in a follow-up PR.