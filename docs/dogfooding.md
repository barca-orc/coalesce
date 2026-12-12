# Dogfooding: merge queue on this repo

Coalesce runs against **[barca-orc/coalesce](https://github.com/barca-orc/coalesce)**. The **barca** application repo is separate and does not use this operator.

End-to-end operator guide: [**merge-queue-on-coalesce.md**](merge-queue-on-coalesce.md).

## Arm a PR

Enable **GitHub auto-merge** on a PR targeting `main` after its PR CI is green ([`armed_auto_merge`](../config/coalesce.github.json); no label).

## Operator

[`.github/workflows/coalesce-queue.yml`](../.github/workflows/coalesce-queue.yml) every 10 minutes (and manual dispatch):

- Builds `coalesce` from this repo
- Persists state under `.coalesce` (Actions cache)
- Runs `coalesce run` with [`config/coalesce.github.json`](../config/coalesce.github.json) and optional Depot config

Manual **live** queue (merges + comments): workflow_dispatch → `write_mode: live`.

Default scheduled runs stay **`dry_run`** until you opt in.

## Batch CI

- **Depot (preferred):** `DEPOT_*` secrets → dispatch [`pr-checks.yml`](../.depot/workflows/pr-checks.yml) on `coalesce/batch-*` refs.
- **GitHub Actions fallback:** [`coalesce-merge-queue-ci.yml`](../.github/workflows/coalesce-merge-queue-ci.yml) when Depot secrets are absent.

## PR CI

- Depot: [`.depot/workflows/ci.yml`](../.depot/workflows/ci.yml) on `pull_request` / `merge_group` (register in the Depot project).
- GitHub: [`.github/workflows/ci.yml`](../.github/workflows/ci.yml).

## Tokens

`GITHUB_TOKEN` in the queue job is enough for this repository (contents, PRs, statuses, actions). Batch Depot runs need `DEPOT_TOKEN` (repo secret).

## Cutover checklist

1. Push `.github/workflows/*` (needs **`workflow`** OAuth scope once).
2. PR CI green on a test PR; enable auto-merge.
3. Run queue `shadow`, then `live` dispatch.
4. Disable GitHub’s built-in merge queue on this repo.