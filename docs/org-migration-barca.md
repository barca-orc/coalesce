# Move coalesce to the **barca-orc** GitHub org (Depot)

Goal: host at **`barca-orc/coalesce`** so Depot CI can target the same org/project as your other repos.

## 1. Transfer the repository

You need **admin** on the source repo and permission to create repos in **barca-orc**.

**GitHub UI (recommended):**

1. [ExSidius/coalesce → Settings → General](https://github.com/ExSidius/coalesce/settings)
2. **Danger zone** → **Transfer ownership**
3. New owner: `barca-orc` (exact org login)
4. An org owner accepts the transfer

**CLI (after `gh auth login` with a PAT that has `repo` + org admin):**

```bash
gh api -X POST repos/OWNER/coalesce/transfer -f new_owner=barca-orc
```

## 2. Local git remote

```bash
git remote set-url origin https://github.com/barca-orc/coalesce.git
git fetch origin
```

## 3. Depot

**Depot does not pick up a transferred repo automatically.** You (or an org admin) must:

1. Ensure the [Depot GitHub App](https://github.com/apps/depot) is installed on the **barca-orc** org with access to **coalesce**.
2. In [Depot](https://depot.dev), attach **barca-orc/coalesce** to a project (or create one) and note the **project id**.
3. Confirm `.depot/workflows/pr-checks.yml` on `main` matches what Depot expects for that project.
2. Add `.depot/workflows/pr-checks.yml` (or your workflow path) on `main`.
3. Org/repo secrets:
   - `DEPOT_TOKEN` — Depot org token (Actions)
   - `GITHUB_TOKEN` — default (already sufficient for queue writes)

Copy [`config/coalesce.depot.json.example`](../config/coalesce.depot.json.example) → `config/coalesce.depot.json` (committed without token; token from `DEPOT_TOKEN` env).

## 4. Operator (Depot + GitHub)

After transfer, push CI workflows (needs **`workflow`** scope on the pushing credential):

```bash
git push origin main   # includes .github/workflows/* once merged
```

[`coalesce-queue.yml`](../.github/workflows/coalesce-queue.yml) runs:

```text
coalesce run \
  --github-config config/coalesce.github.json \
  --depot-config config/coalesce.depot.json \
  ...
```

Use workflow_dispatch `write_mode: shadow` before `live`.

## 5. Releases

- Re-create **`v0.0.1`** on **barca-orc/coalesce** if needed (`git push origin v0.0.1` or a new patch tag).
- Install URLs use `github.com/barca-orc/coalesce`.

## 6. Checklist

- [ ] Repo transferred and remote updated
- [ ] `config/coalesce.github.json` owner = `barca-orc`
- [ ] `config/coalesce.depot.json` project id + workflow path set
- [ ] Depot workflow file in repo
- [ ] `DEPOT_TOKEN` secret on barca-orc/coalesce
- [ ] `coalesce depot-smoke` green on a throwaway ref
- [ ] Queue workflow pushed; shadow run → live