# Rubric grades (releases included)

Evidence target: **≥8/10** on every product row — see [eight-of-ten.md](eight-of-ten.md). Engine axes remain **9** per [engine-completion-rubric.md](engine-completion-rubric.md).

| Dimension | Grade | Evidence |
|-----------|-------|----------|
| Engine | **9** | Core/extended fuzz gates, 56 fixtures, reconcile — [`engine-completion-rubric.md`](engine-completion-rubric.md) |
| Blame / flake / red-base | **8** | 12-case gate + `decide_with_replay_rules`, job overlays, `RunTipChecks`, import/conftest parsers (0.0.4) |
| Connectors (live-shaped) | **7→8** | Wiremock + `depot-smoke` CLI + **Depot smoke** workflow (manual A1); live proof = operator runs workflow once |
| Runner / loop | **8** | Budget loop, CAS, mid-bisect memory + Depot restart, failure pipeline journal, `replay_scoreboard` |
| Historical proof (C13) | **7→8** | CI: `failure_replay_corpus` + `batch_blame_fixtures` **12/12**; prod 51-case import still optional for 9 |
| Shadow / cutover | **8** | `RunWriteMode`, shadow refs, queue scoreboard **artifact** each run; week comparison = operator (C15) |
| Integration / cutover (was Sciemo) | **7** | [org-migration-barca.md](org-migration-barca.md), barca-orc dogfood; second consumer repo still optional |
| **Releases** | **7→8** | `release.yml` multi-arch; `release-tag.yml` on `ubuntu-latest`; published **v0.0.4** asset = operator after green `CI` |
| **Dogfooding** | **7→8** | Queue workflow + Depot/GHA CI; **`CI` green on `main`** = gate for 8 |
| **DX** | **8** | Placeholder-only Depot docs, relative links, `verify-eight-of-ten.sh`, local queue scripts |

## Raise to 8 (operator)

- Run **Depot smoke** workflow once (connectors **8** sustained).
- Keep **`CI`** green on `main` (dogfooding **8**).
- Tag **v0.0.4** via `chore(release): v0.0.4` or manual `release.yml` (releases **8**).
- Import prod replay corpus when available (C13 **9**).