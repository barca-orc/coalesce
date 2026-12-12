# Depot under **barca** (not Sciemo)

`coalesce` lives on GitHub as **barca-orc/coalesce**. Its Depot **project and CI authorization** must sit in the **barca** Depot organization—the same org where you installed the Depot GitHub App on `barca-orc`.

This repo must **not** use Sciemo’s Depot org (`z1l6dpr506`) for coalesce long-term.

## If you “lost” the coalesce Depot project

During a mistaken cleanup, project **`zxm54h12xn`** (`coalesce` under **Sciemo’s** Depot org `z1l6dpr506`) was **deleted** with `depot projects delete`. Depot does not undelete projects; you need a **new** project id.

That id was only ever under **Sciemo’s Depot org**, even though `config/coalesce.depot.json` pointed at **barca-orc/coalesce** on GitHub. If that was the only project you had wired to barca, recreating is:

```bash
export DEPOT_ORG_ID=<BARCA_DEPOT_ORG_ID>   # barca's Depot org — not z1l6dpr506 unless you accept Sciemo
./scripts/recreate-depot-project.sh
```

Old config for reference (do not reuse this id):

```json
{"project_id":"zxm54h12xn","owner":"barca-orc","repo":"coalesce","workflow_path":"pr-checks.yml"}
```

Update **barca-orc/coalesce** GitHub secrets `DEPOT_PROJECT_ID` and any CI secrets to the **new** id.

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