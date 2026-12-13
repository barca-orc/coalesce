# coalesce feedback (re-audited at v0.0.7, f1c4b55)

Earlier audits: v0.0.4, v0.0.5 (c3e6fc2), v0.0.6 (5196b4a). Line numbers are v0.0.7. "Run" = seen in a run; "Read" = from the code only. Writer and shadow tests used a mock GitHub and Depot server that follows GitHub's documented rules. v0.0.7 is one commit, so every "in f1c4b55" below is that commit.

**Status at f1c4b55: 3 of 22 items fixed, 6 partly, 13 not. 5 new.** Not ready for shadow. Not ready to write.

## What got better
- A passing batch now lands: five PRs, five merges, each with its own head SHA (item 10).
- A suite that runs past 60 s and then passes now lands with one suite. At v0.0.6 the same run started six and rejected three PRs (item 12).
- One broken case no longer stops the whole corpus replay (item 8).

## Fix first
1. A merge conflict, or one 502 on a merge call, crashes every tick from then on (items 11 and 16).
2. A suite that runs past 60 s and then fails crashes every tick from then on (item 23). The same bug hides every failure from shadow (item 3).
3. A red target branch stops the queue for good, and one PR is still rejected (items 20 and 24).
4. Landing can merge a commit that no suite tested (item 25).
5. Batches below five PRs never start, which also strands the PRs left over after a reject (item 2).

## Shadow blockers
1. **Every run is a dry run. FIXED in 5196b4a.** Run. Left over: `scripts/run-queue-local.sh:14` still passes nothing for `live`, so that script is still a dry run.
2. **1 to 4 armed PRs wait forever. NOT FIXED.** Run, in shadow and live. The batch size of 5 is hard-coded (`coalesce-engine/src/state.rs:82`, used at `run_loop.rs:275`) and the runner never sends `FormationDeadlineElapsed` or `FlushBatchFormation`. It also hits every failed batch: with five PRs and one culprit, the other four pass together, go into a new batch of four, and never land. They landed only when a sixth PR was waiting. Fix: put batch size and wait time in config, send the deadline event each tick, and land a set that has already passed instead of testing it again.
3. **Shadow never reaches a decision. NOT FIXED; the lookup is better in f1c4b55.** Run: three or four ticks, no branches created and no suites started, which is right, but no decision either.
   - A forming batch can now find another queue's run, but only on a branch named exactly `<prefix><coalesce batch number>` (`host_view.rs:189`). A queue that names its branches any other way, for example with a run id, is never seen.
   - When the name does match, the batch is marked Failed, but nothing is journalled. The run id has lost its `depot-run-` prefix by then, so `failure_observe.rs:81` returns "no decision" and the caller drops the result. With that prefix handled in two places in a scratch copy, `--shadow` did journal a decision with no host writes.
   - The other queue's result is applied to coalesce's own PR list. The two lists are never compared, so a chance match on the batch number blames the wrong PRs.
   - Fix: read the other queue's runs by a configurable branch pattern, take the PR list and SHA from them, and score those batches. Add a test that starts from an empty state directory and ends with a journalled decision.

   `--shadow-simulate` does decide, but it creates branches and starts CI on the host.

## Blame
The blame code is unchanged in f1c4b55 and the replay scores are the same as at v0.0.6 in every mode.

4. **An unknown tip result counts as "passed on tip". NOT FIXED.** Run. `job_observation.rs:74` uses `!is_failed(tip)`, so empty or skipped blames the PR. Fix: require an explicit `passed`; otherwise ask for a tip run.
5. **Failures already red on the tip are added to the PR's own failures. NOT FIXED.** Run. `job_observation.rs:78`. Fix: subtract them.
6. **The wrong PR is rejected on import evidence alone. NOT FIXED.** Run. Two PRs, only the first touches code the failing test imports: the second, docs-only PR is rejected. `replay_outcome.rs:31` accepts any PR in a culprit set, and `infer_culprit_sets` (`evidence.rs:103`) adds the neighbour to that set. Fix: imports may only order the bisect; a reject needs a confirming run.
7. **`log.txt` hides the import evidence. NOT FIXED.** Run. `overlay_production_observation` (`failure_replay.rs:179`) replaces repo-relative test paths with paths relative to the test folder, which match no file. Fix: resolve log paths against the source roots, and keep the original path if that fails.
8. **One bad input aborts everything. PARTLY; the replay half is fixed in f1c4b55.** Run. A bad case is now a row with an `error` field, and the other cases still run. Inside one case, a single Python file with a syntax error still loses the whole case, even when the PR never touches that file. Fix: skip and report that file.
9. **Replay is slow. NOT FIXED.** Run. 31 s mean and 52 s at most per case, with four running at once (43 s and 65 s at v0.0.6). The code did not change, so the gain is a quieter machine. Nearly all of it is file-existence checks. Fix: index the tree once.

## Writer blockers
10. **Landing sends the wrong SHA. FIXED in f1c4b55 for the case reported.** Run: all five PRs merged. The fix reads the PR head at the moment of landing, which opens item 25.
11. **A conflicting PR wedges the queue. PARTLY in f1c4b55, and worse in effect.** Run: the tick now crashes, which v0.0.6 had stopped, and so does every later tick. The connector names the right PR (`github/mod.rs:172`), but the error prints as `vcs: COALESCE_TREE_CONFLICT:3:...`, so the `strip_prefix` at `coalesce-effects/src/lib.rs:39` never matches and the error goes up to a panic (`main.rs:315`). The next tick creates the same batch branch again, gets a 422, and panics too. With only the match repaired in a scratch copy, the retry hits the same 422 and panics, so both need fixing. Fix: use an error variant instead of text in a message, and delete or reset the batch branch before a retry.
12. **CI longer than 60 s. PARTLY in f1c4b55.** Run. The run id is kept and read again on the next tick, with one suite in total. A run that then passes lands. A run that then fails crashes (item 23).
13. **Removing a PR does not disarm it. NOT FIXED.** Run on the mock. `DELETE /pulls/{n}/merge` (`client.rs:207`) is not a GitHub endpoint and the 404 is taken as success. Fix: use the GraphQL `disablePullRequestAutoMerge` mutation.
14. **PR selection is too wide. NOT FIXED.** Read. `client.rs:289`: one page of 100, and no check of base branch, draft or approval; disarmed or closed PRs and new head commits are not noticed. The changed-file list (`client.rs:264`) is one page too, and GitHub's default page is 30 files, so blame sees only part of a larger PR. Fix: page, filter, and dequeue on change.
15. **The wrong job's log can be read. NOT FIXED.** Run. `depot/mod.rs:109` takes the first job that failed or finished. With a passing lint job listed before the failed test job, the failure list is empty and no culprit is named. Fix: take failed jobs only, and all of them.
16. **No timeouts, retries or rate-limit handling, and state is on one disk. NOT FIXED.** Run for the 502: it is no longer treated as a conflict (f1c4b55), but it now crashes the tick, and every later tick fails with a 422 because the batch branch exists. One 502 stops the queue until someone deletes the branch by hand. Fix: retry on 5xx and 429, treat a 422 "already exists" as a branch to reset, and keep state somewhere that survives the runner.

## Tests and docs
17. **The connector tests mock GitHub behaviour that GitHub does not have. PARTLY in f1c4b55.** Read. The landing test now expects the PR head. The disarm call (item 13) is still mocked as working, and no test covers a conflict from the connector through to the engine, which is how item 11 got through. f1c4b55 adds no tests. Fix: test against a throwaway repo.
18. **The replay gate counts "defer" as a pass on no-fix cases. NOT FIXED.** Doing nothing scores full marks there. Report defers separately.
19. **Deleted files and PRs with several commits are not represented in replay trees. NOT FIXED.** Read.

## Found at v0.0.6
20. **The target branch is never checked when a batch fails. PARTLY in f1c4b55.** Run. The engine now reads the check runs on the target tip, but compares their names with test ids such as `tests/test_a.py::test_a` (`command_exec.rs:372-384`). Check runs are named after jobs, so:
    - a normal job name does not match, and healthy PRs are rejected as before (4 of 5, 16 suites, none on the target branch);
    - a short name matches too much: a failed check called `tests` matches every test under `tests/`, so an unrelated red check stops the queue;
    - no check runs, or an API error, also means blame as before.

    When it does match, the engine says "not blaming queued pull requests", yet the decision already in the journal still rejects one PR on the next tick. The check also runs only when the failure is found inside the poll. A failure picked up on a later tick (item 23) skips it; seen in the scratch copy. Fix: run the failing job on the target branch and compare test ids, and write no decision when the base is broken.
21. **If the tip check times out, it reads as a green tip. FIXED in f1c4b55.** Read only: `command_exec.rs:491` now journals `tip_validation_deferred` and rejects nobody. The path runs only for a batch of one, which batches of five never reach.
22. **The engine rejects PRs its own classifier would not. PARTLY in f1c4b55.** Run. The scoreboard now has `prs_rejected`, but it counts journalled decisions, not what happened to each PR. Four PRs rejected showed as 2, because one PR was counted twice; a healthy PR rejected after a flaky run showed as 0. Fix: count evictions.

## New at v0.0.7
23. **A suite that outlasts the poll and then fails crashes every tick.** Run: `Ci("bad run id")`. The host view stores the run id without its `depot-run-` prefix (`host_view.rs:149`), and `run_loop.rs:62` passes it to a call that needs the prefix. The same crash follows a failure that was put off because target checks were still running (`command_exec.rs:355`), which on a busy target branch is the usual case. The code is older; f1c4b55 is the first version that reaches it. With the prefix handled in a scratch copy, the crash goes away. Fix: keep one form of the id, as a type.
24. **A red target branch stops the queue for good.** Run: ten PRs, target red, then green; seven more ticks and nothing started. `state.rs:1409` sets `queue_halted` but not `target_branch_red`. The only event that lifts the halt is sent when `target_branch_red` differs from the host (`reconcile.rs:102`), and here both say "not red". Fix: set both, and read target health from the same source in both places.
25. **Landing can merge a commit that no suite tested.** Run: a PR got a new commit while its batch was being tested; the new head was merged and marked "Tested by coalesce merge queue". `github/mod.rs:182-190` ignores the tested revision and reads the head at landing time. Fix: save each PR's head when the batch is built, send that as `sha`, and let GitHub's 409 send the PR back to the queue. Also check that the base has not moved.
26. **A healthy PR is rejected after one flaky suite.** Run, also at v0.0.6. The first suite failed and its rerun passed, so the decision was "retry, reject nobody". The engine bisected anyway, every part it tested passed, and it rejected the last PR by elimination without testing it. Fix: when the rerun passes, treat the batch as passed or test it again; never reject a PR that has not failed on its own.
27. **A PR that passed alone is still rejected.** Run, also at v0.0.6. Blame named PR 2 from imports; the bisect then tested PR 2 alone and it passed, found the real culprit (PR 4), and rejected it. On the next tick the first decision was applied and PR 2 was rejected as well. Fix: drop a pending decision once a later run contradicts it.
