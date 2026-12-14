# Running the merge queue on **barca-orc/coalesce**

**barca-orc/barca** uses GitHub’s merge queue and Depot CI; it does **not** run this engine. This repository dogfoods **coalesce** as its own merge queue.

## What you do day to day

1. Open PRs against `main`.
2. Wait for **PR CI** (Depot `CI / test` from [`.depot/workflows/ci.yml`](../.depot/workflows/ci.yml), or GitHub **`CI`** from [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)).
3. Enable **GitHub auto-merge** on each PR you want in the queue (no label — [`armed_auto_merge`](../config/coalesce.github.json) is `true`).
4. The **[Coalesce queue](../.github/workflows/coalesce-queue.yml)** operator (every 10 minutes, or manual dispatch) batches armed PRs, runs **batch CI** on `coalesce/batch-*`, and merges when green.

Turn off **GitHub’s native merge queue** on this repo so only coalesce lands PRs.

## Operator modes

| Mode | How | Effect |
|------|-----|--------|
| `dry_run` | Schedule default | Plan only; journal + replay |
| `shadow` | `workflow_dispatch` | Dispatch CI / writes on shadow refs where configured |
| `live` | `workflow_dispatch` | Real batch refs, CI, merges |

Local equivalent: [`scripts/run-queue-local.sh`](../scripts/run-queue-local.sh) with `GITHUB_TOKEN`, optional `DEPOT_TOKEN`, and gitignored `config/coalesce.depot.json`.

## Batch CI backend

| Secrets | Batch CI |
|---------|----------|
| `DEPOT_PROJECT_ID` + `DEPOT_TOKEN` in Actions | Depot [`pr-checks.yml`](../.depot/workflows/pr-checks.yml) on the batch ref |
| Neither | GitHub [`coalesce-merge-queue-ci.yml`](../.github/workflows/coalesce-merge-queue-ci.yml) |

PR CI should stay on Depot or GHA `ci.yml` so auto-merge prerequisites clear before the operator arms the PR.

### Run selected checks during failure isolation

Set `scoped_ci` in the GitHub repository configuration for either CI backend. Set `workflow` to a diagnostic workflow and `independent_checks` to the stable check keys that it can run individually. For Depot use job keys. For GitHub Actions use workflow job names. List additional CI configuration and script paths in `ci_paths`.

The workflow accepts `coalesce_checks` as a JSON array of check keys. After running the selection, print one standalone receipt in the failed run's logs. For example, `COALESCE_CHECKS {"revision":"<tested SHA>","checks":["unit"]}`. Preserve the received order and report the revision that actually ran.

Coalesce accepts a scoped failure for isolation only when the receipt matches the tested revision and every requested check. Full CI runs if any failed check cannot be selected, a batch changes protected CI files, or the result cannot be verified. To use a scoped pass, set `receipt_job` to a dedicated job that runs after the full selection and emits the same receipt only after verifying that every requested check passed. A verified scoped pass advances the probe only. Landing still requires full CI.

## Repo settings (one-time)

1. **Secrets:** `DEPOT_TOKEN`, `DEPOT_PROJECT_ID` (from `depot projects list` or the Depot dashboard — see [`depot-barca-org.md`](depot-barca-org.md)).
2. **Branch protection on `main`:** required check matches your PR CI (e.g. Depot **`test`** or GHA **`rust`**); allow **auto-merge**.
3. **Push workflows:** `gh auth refresh -h github.com -s workflow` then `git push origin main` (see [`run-without-workflow-scope.md`](run-without-workflow-scope.md)).
4. After shadow looks good: **Actions → Coalesce queue → Run workflow → `write_mode: live`**.

## After a batch merge

Coalesce sets commit status context **`coalesce / tested`** on the merged SHA ([`tested_status_context`](../config/coalesce.github.json)). You can require that on `main` if you want landed commits to show queue-tested state explicitly.