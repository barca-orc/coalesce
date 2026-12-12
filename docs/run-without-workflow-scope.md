# Run the queue without pushing new GitHub workflows

Cursor’s GitHub OAuth token often lacks the **`workflow`** scope, so git cannot push **any** change under `.github/workflows/` (including edits to `ci.yml`).

## Option A — You push workflows (one time)

On your machine:

```bash
gh auth refresh -h github.com -s workflow
cd coalesce
git pull
git push origin main   # includes ci.yml workflow_dispatch queue job on local main
```

Or paste the updated [`ci.yml`](../.github/workflows/ci.yml) in the GitHub UI.

Then: **Actions → CI → Run workflow** → `coalesce_queue` = `dry_run`, then `shadow`, then `live`.

## Option B — Run locally (no Actions)

```bash
export GITHUB_TOKEN=ghp_...   # repo scope: contents, PRs, statuses, actions
export DEPOT_TOKEN=...        # from Depot org token (apps configured)
export DEPOT_PROJECT_ID=... # Depot project that owns barca-orc/coalesce
export GITHUB_TOKEN=...       # fine-grained or classic PAT on barca-orc/coalesce

./scripts/depot-smoke-local.sh
./scripts/run-queue-local.sh dry_run
./scripts/run-queue-local.sh shadow
./scripts/run-queue-local.sh live
```

State lives in `.coalesce/` (or `COALESCE_STATE_DIR`).

## Releases without workflow scope

```bash
gh auth refresh -h github.com -s workflow   # or use a fine-grained PAT with Contents + Releases
gh release create v0.0.1 -R barca-orc/coalesce ...
```

Or create the release in the GitHub UI and upload assets manually.