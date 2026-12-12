# Batch-blame replay corpus: seven improvements

Written for production replay against real batch failures (no private names). **Status (0.0.4):** items 1–7 are implemented in blame, replay, and engine; re-run production corpus after each attribution/import change.

Items 1–3 were code-vs-case gaps; 4–7 came from replay scoring.

## 1. Imports resolve only from the workspace root

`python_module_to_file("pkg.lib.x")` always becomes `pkg/lib/x.py` at the root. In a monorepo where the package lives under `apps/foo/`, no absolute import ever maps to a real file, so the closure is empty. This is the main reason 29 of 38 real cases found no evidence.

- **Fix:** discover source roots (directories holding `pyproject.toml`, `pytest.ini` or `conftest.py`, or a config list) and try each.
- **Also** resolve `from pkg import submodule` and `pkg/__init__.py`.

## 2. `conftest.py` is invisible

One case's PR changed the `conftest.py` beside the failing test and got no blame. Every `conftest.py` from the test's directory up to the root should count as imported by that test.

## 3. A one-PR batch should never defer

29 of the 48 cases are a single PR on the tip; all 7 no-fix ones and 22 of the 28 real ones (79%) defer. With one candidate there is nothing to bisect. The only question is "PR or base?", and the only way to answer it is to run the failed jobs on the tip alone. That should be an explicit engine command, and its result should feed `develop_failed`.

## 4. Make red base a first-class outcome

Seven of the ten no-fix PRs later merged after nothing but a merge of the base branch, and every failed job had failed on both attempts. So they were not flakes, and retry would not have saved them. Today the case format can only express this if someone hand-writes `develop_failed`, which makes the gate circular.

- Replay should derive observations from `observed_jobs.json` (per-job, per-attempt status) and `log.txt`.
- It should also accept a `tip_jobs.json` holding the tip-run result.

## 5. Two wrong rejections to debug

- Batch of 8, failure in the last PR's prefix: coalesce rejected the second PR in arming order, which production landed fine. Import overlap alone picked it.
- Batch of 3, no-fix: coalesce rejected the last PR on import evidence, the same mistake production made.
- **Suggested rule:** import evidence alone can order the bisect but cannot reject. A reject needs a confirming run.

## 6. The gate passes no-fix cases for the wrong reason

Eight of ten "pass" only because the outcome is defer. Replay should follow the defer through: simulate the bisect or tip check using the recorded attempts, and score the final outcome. Otherwise "zero rejects on no-fix" is satisfied by doing nothing.

## 7. README and code disagree, and the loader is heavy

- The README says a no-fix case passes with no reject; `row_from_pipeline` also requires `land` and `retry` to match.
- Each case needs a full copied `base/` tree (3.6 GB for 48 cases, 2 minutes). Accepting a git repo path plus `base_sha` and per-PR commit SHAs would remove both costs and represent deleted files, which overlays cannot.

**Priority:** 1 and 2 move replay score most. 3 and 4 are what would make coalesce better than a naive queue (same blind spot on red base / single-PR defer).

Re-run the corpus on each push that touches attribution, imports, or replay.