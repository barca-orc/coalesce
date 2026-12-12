# Depot under **barca** (not Sciemo)

`coalesce` lives on GitHub as **barca-orc/coalesce**. Its Depot **project and CI authorization** must sit in the **barca** Depot organization—the same org where you installed the Depot GitHub App on `barca-orc`.

This repo must **not** use Sciemo’s Depot org (`z1l6dpr506`) or the old `coalesce` project id that was created there by mistake.

## CLI: use the barca Depot org

Your login may list multiple orgs. Switch before creating projects or running CI:

```bash
depot org list
depot login --org-id <BARCA_DEPOT_ORG_ID>
depot projects list
```

If you only see **sciemo**, you are not a member of barca’s Depot org yet—an admin must invite you in [Depot](https://depot.dev).

## Create the coalesce project in barca

```bash
export DEPOT_ORG_ID=<BARCA_DEPOT_ORG_ID>
depot projects create coalesce --organization "$DEPOT_ORG_ID"
# note the project_id from JSON output

export DEPOT_PROJECT_ID=<new-project-id>
./scripts/ensure-depot-config.sh   # writes gitignored config/coalesce.depot.json
```

In the Depot dashboard: connect **barca-orc/coalesce** to that project for **Depot CI** (fixes `permission_denied` on `depot ci run`).

## Smoke

```bash
depot login --org-id <BARCA_DEPOT_ORG_ID>
./scripts/depot-smoke-local.sh
```

Optional: `export DEPOT_ORG_ID=...` so scripts pass `--org` to the CLI.

## GitHub Actions secrets (barca-orc/coalesce)

- `DEPOT_TOKEN` — token from the **barca** Depot org (not Sciemo)
- `DEPOT_PROJECT_ID` — project id from `depot projects create` above