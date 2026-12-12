# Contributing

Thanks for helping build coalesce.

## Development

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Crate boundaries

- Put merge semantics in `coalesce-engine`.
- Put I/O behind traits in `coalesce-effects` (new adapters = new crates).
- Put AST/import analysis in `coalesce-parser-*` only.

## Test fixtures

Place minimal monorepo snapshots under `tests/fixtures/<case-name>/` with a `manifest.toml` describing expected graph edges and engine transitions. We will add a harness crate once the first fixtures land.

## Pull requests

- One logical change per PR when possible.
- Include or update tests for engine/parser behavior.
- Do not commit secrets or `.env` files.