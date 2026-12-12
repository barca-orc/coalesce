# Running blame fixtures in Rust

```bash
cargo test -p coalesce-blame
```

This checks `implicated_by_imports` from each `answer.json` against:

- **Python** — Ruff (`ruff_python_parser` / AST import walk)
- **TypeScript** — [oxc](https://oxc.rs) parser for static `import` declarations
- **CI strings** — `coalesce_parser::parse_failure_reference` and `scan_ci_log` for pytest node IDs, test paths, and `path:line` spans

Fixtures live under `cases/`; materialization follows the layout in `README.md` (copy `base/`, overlay `prs/<n>/` in arming order).