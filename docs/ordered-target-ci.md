# Ordered target CI

When a test fails twice on a PR's isolated tree and the dependency graph clears the PR, Coalesce checks the same test on the target in the observed file order before it can reject the PR.

## Record the isolated run

For serial pytest jobs, run `python scripts/coalesce-ordered-pytest.py` with the job's normal pytest arguments. The wrapper records the executed file order and checkout SHA in a `COALESCE_TEST_ORDER_V1` receipt. It uses pytest's collection and test-running hooks. [pytest hook reference](https://docs.pytest.org/en/stable/reference/reference.html#hooks)

Coalesce selects the prefix through the last failing file. An ambiguous path or a parallel job cannot supply a usable order. The ordered workflow must run the same environment and test configuration as the isolated run.

## Enable the target workflow

Install `coalesce-ordered-target.yml` in `.github/workflows/` for GitHub Actions or `.depot/workflows/` for Depot. Coalesce discovers the file on the configured target branch at startup. If it could not find the workflow, it checks again when it needs ordered validation or revisits a hold. If you use a different name, set `ordered_ci_workflow` in the active provider configuration to override discovery. The workflow must accept a string input named `coalesce_test_order`. Coalesce dispatches it against the target revision. It passes a JSON object with the requested `files` and `tests`.

For GitHub Actions, declare the input under `workflow_dispatch` and pass it through the environment. [GitHub workflow dispatch documentation](https://docs.github.com/en/rest/actions/workflows#create-a-workflow-dispatch-event)

```yaml
on:
  workflow_dispatch:
    inputs:
      coalesce_test_order:
        required: true
        type: string
```

After checkout and dependency setup, run the wrapper with the input. Use equivalent workflow input wiring on Depot.

```yaml
- run: python scripts/coalesce-ordered-pytest.py
  env:
    COALESCE_TEST_ORDER: ${{ inputs.coalesce_test_order }}
```

The target receipt must show the requested revision and exact file order, and include the failing test IDs that actually ran. A passing workflow with a missing or mismatched receipt cannot authorize rejection. When the target reproduces the failure, the PR gets an ordinary rerun.

Live mode warns at startup when the active provider has neither a discovered workflow nor an explicit override. The hold comment lists both setup options. Without a usable workflow or receipt, the queue comments once for that PR head and schedules one ordinary retry after 15 minutes by default, or the value of `--target-recheck-secs`. If the retry still needs order evidence, the result is deferred for review. Adding the missing workflow and restarting the runner gives that head one additional validation attempt. A new commit also reopens validation. Run polling observes `--target-run-limit-secs`.

The journal records the order, revision, run ID, test IDs and outcome. For corpus replay, the observation overlay accepts the verified test IDs under `target_passed_in_pr_order` or `target_failed_in_pr_order`.
