# Depot for **barca-orc/coalesce**

**barca-orc/coalesce** on GitHub should use a Depot **project in the same Depot organization** where the [Depot GitHub App](https://github.com/apps/depot) is installed for **barca-orc**. PR CI, batch CI, and local `depot ci run` all need that project linked to this repo in the Depot dashboard.

Do not point this repo at a unrelated Depot org or a deleted project—use org and project ids from your own `depot org list` / `depot projects list` after `depot login`.

## One-time setup

1. Install the Depot app on **barca-orc** with access to **coalesce**.
2. Pick the correct Depot org and log in:

```bash
depot org list
depot login --org-id <YOUR_DEPOT_ORG_ID>
depot projects list
```

3. Create a project (or reuse an existing one for this repo):

```bash
export DEPOT_ORG_ID=<YOUR_DEPOT_ORG_ID>
depot projects create coalesce --organization "$DEPOT_ORG_ID"
# note project_id from the JSON output

export DEPOT_PROJECT_ID=<YOUR_PROJECT_ID>
./scripts/ensure-depot-config.sh   # writes gitignored config/coalesce.depot.json
```

4. In the Depot dashboard: connect **barca-orc/coalesce** to that project for **Depot CI** (fixes `permission_denied` on `depot ci run`).

5. Set GitHub repo secrets on **barca-orc/coalesce**:

- `DEPOT_TOKEN` — API token from that Depot org
- `DEPOT_PROJECT_ID` — the `project_id` from step 3

Local config shape (see [`config/coalesce.depot.json.example`](../config/coalesce.depot.json.example); never commit tokens):

```json
{
  "project_id": "<YOUR_PROJECT_ID>",
  "owner": "barca-orc",
  "repo": "coalesce",
  "workflow_path": "pr-checks.yml"
}
```

## Recreate after delete

Depot does not undelete projects. If a project was removed, create a new one (`depot projects create` or [`scripts/recreate-depot-project.sh`](../scripts/recreate-depot-project.sh)), update `DEPOT_PROJECT_ID` in GitHub secrets and gitignored `config/coalesce.depot.json`.

## Smoke

```bash
depot login --org-id <YOUR_DEPOT_ORG_ID>
./scripts/depot-smoke-local.sh
```

Optional: `export DEPOT_ORG_ID=...` so scripts pass `--org` to the CLI.