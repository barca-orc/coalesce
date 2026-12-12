# Dogfooding: merge queue on this repo

Coalesce runs against **barca/coalesce** (after [org transfer](org-migration-barca.md)). Use **GitHub Actions** for batch CI and/or **Depot** when `config/coalesce.depot.json` is present.

## Arm a PR

Enable **GitHub auto-merge** on a PR targeting `main` after required checks pass (see [`engine-assumptions.md`](engine-assumptions.md) A1).

## Operator

[`.github/workflows/coalesce-queue.yml`](../.github/workflows/coalesce-queue.yml) every 10 minutes (and manual dispatch):

- Builds `coalesce` from this repo
- Persists state under `.coalesce` (Actions cache)
- Runs `coalesce run` with [`config/coalesce.github.json`](../config/coalesce.github.json)

Manual **live** queue (merges + comments): workflow_dispatch → `write_mode: live`.

Default scheduled runs stay **`dry_run`** so we do not land PRs until operators opt in.

## Batch CI

[`.github/workflows/coalesce-merge-queue-ci.yml`](../.github/workflows/coalesce-merge-queue-ci.yml) runs on:

- `workflow_dispatch` (coalesce triggers this on `coalesce/batch-*` refs)
- pushes to `coalesce/batch-*`

Same gates as main CI (fmt, clippy, test).

## Tokens

`GITHUB_TOKEN` in the workflow job is enough for this repository (contents, PRs, statuses, actions).

## Cutover checklist

1. Run shadow (`write_mode: shadow`) for a week; compare `coalesce replay` to expectations.
2. One PR to switch schedule default to `live` or run live dispatch during low traffic.
3. Disable GitHub’s built-in merge queue on the repo if enabled (single writer).