# coalesce

Open-source merge queue engine for **Python**, **TypeScript**, and **Rust** monorepos — inspired by tools like Mergify and Trunk Merge Queue, with a small, testable core and swappable integrations.

## Goals

- **Correctness first**: speculative merge batches, CI gating, and explicit queue state — driven by fixtures before any cloud wiring.
- **Modular Rust workspace**: pure engine, async effect ports, per-language parsers — each crate builds and tests independently.
- **Affected-test selection**: language parsers build a shared [`DependencyGraph`](crates/coalesce-parser/src/graph.rs) so CI runs only what changed (transitive rules TBD with your fixtures).

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│  coalesce-runner (CLI / future webhook host)                │
└───────────────┬───────────────────────────────┬─────────────┘
                │                               │
        coalesce-engine                 coalesce-parser-*
     (pure state machine)              (rust / python / typescript)
                │
        coalesce-effects ──► implementations: GitHub, Depot, … (later crates)
```

| Crate | Responsibility |
|-------|----------------|
| `coalesce-engine` | Queue + batch lifecycle, `EngineEvent` → `EngineCommand` |
| `coalesce-effects` | `VcsPort`, `CiPort`, `NotifyPort` traits + command dispatcher |
| `coalesce-parser` | Graph types + `LanguageParser` / `ParserRegistry` |
| `coalesce-parser-{rust,python,typescript}` | Ecosystem-specific graph builders |
| `coalesce-runner` | `coalesce doctor`, `coalesce simulate-enqueue` |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for layering rules and extension points.

## Quick start

```bash
cargo build
cargo test
cargo run -p coalesce-runner -- doctor --workspace .
cargo run -p coalesce-runner -- simulate-enqueue --pr 1
```

## Releases

Tagged builds (`v0.1.0`, …): see [docs/releases.md](docs/releases.md) for the GitHub Actions workflow (multi-platform `coalesce` + `SHA256SUMS.txt`).

This repo dogfoods coalesce as its merge queue — [docs/merge-queue-on-coalesce.md](docs/merge-queue-on-coalesce.md) (the **barca** app repo does not use coalesce). Hosted in **[barca-orc](https://github.com/barca-orc/coalesce)**; Depot setup: [docs/depot-barca-org.md](docs/depot-barca-org.md). **Quality bar:** [docs/eight-of-ten.md](docs/eight-of-ten.md) (`./scripts/verify-eight-of-ten.sh`).

## Test fixtures (next step)

Add scenario repos under `tests/fixtures/` (see `tests/fixtures/README.md`). The engine and parsers should be validated against those before adding GitHub/Depot adapters.

## License

MIT — see [LICENSE](LICENSE).

## Contributing

Contributions welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) and open issues for design questions before large integrations.