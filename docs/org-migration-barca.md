# Move coalesce to the **barca** GitHub org (Depot)

Goal: host at **`barca/coalesce`** so Depot CI can target the same org/project as your other repos.

## 1. Transfer the repository

You need **admin** on `ExSidius/coalesce` and permission to create repos in **barca**.

**GitHub UI (recommended):**

1. [ExSidius/coalesce → Settings → General](https://github.com/ExSidius/coalesce/settings)
2. **Danger zone** → **Transfer ownership**
3. New owner: `barca` (exact org login)
4. An org owner accepts the transfer

**CLI (after `gh auth login` with a PAT that has `repo` + org admin):**

```bash
gh api -X POST repos/ExSidius/coalesce/transfer -f new_owner=barca
```

## 2. Local git remote

```bash
git remote set-url origin https://github.com/barca/coalesce.git
git fetch origin
```

## 3. Depot

1. In [Depot](https://depot.dev), add or link the **barca/coalesce** GitHub repo to your project.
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

- Tag `v0.0.1` already exists on **ExSidius/coalesce**; after transfer, releases live under **barca/coalesce** (same tag can be re-pushed).
- Update install URLs in release notes to `github.com/barca/coalesce`.

## 6. Checklist

- [ ] Repo transferred and remote updated
- [ ] `config/coalesce.github.json` owner = `barca`
- [ ] `config/coalesce.depot.json` project id + workflow path set
- [ ] Depot workflow file in repo
- [ ] `DEPOT_TOKEN` secret on barca/coalesce
- [ ] `coalesce depot-smoke` green on a throwaway ref
- [ ] Queue workflow pushed; shadow run → live