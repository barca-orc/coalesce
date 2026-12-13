# coalesce feedback (re-audited at 13d3e75, workspace 0.0.10, untagged)

Earlier audits: v0.0.4, v0.0.5 (c3e6fc2), v0.0.6 (5196b4a), v0.0.7 (f1c4b55). Since then there are three commits: 7761811 (v0.0.8), cffaab5 (0.0.9, untagged) and 13d3e75 (0.0.10, untagged). Line numbers are 13d3e75. "Run" = seen in a run; "Read" = from the code only. Writer and shadow tests used a mock GitHub and Depot server that follows GitHub's documented rules.

**Status at 13d3e75: of the 27 earlier items, 12 fixed, 12 partly, 3 not. 14 new (28 to 41).** Not ready to shadow a queue whose branch names carry no PR numbers. Not ready to write.

## What got better
- No tick crashed in any scenario. At v0.0.7 a conflict, a 502 or a slow failing suite crashed every tick.
- One to four armed PRs start and land (item 2).
- A red target branch stops the queue and a green one starts it again, when Depot has a run for the target tip (items 20 and 24).
- An unknown result on the tip no longer blames a PR (items 4 and 5).
- Shadow journals a real decision with no host writes, for the first time, when the branch names its PRs (item 3).

## Fix first
1. Batches tested against an old target branch land together, and no suite has tested that mix (item 28).
2. One Depot 502, or a long GitHub outage, stops a batch for good with no error (item 29).
3. A failed merge call removes a healthy PR, and the rest land as a set no suite tested (item 30).
4. A healthy PR is rejected from imports before the bisect finishes, or after one flaky suite (items 6, 26, 27 and 38).
5. For shadow: judge the other queue's batch as it is, with its own PR list, instead of waiting for coalesce to form the same one (items 3 and 36).

## Shadow blockers
1. **Every run is a dry run. FIXED in 5196b4a**; the script that was left over in cffaab5. `scripts/run-queue-local.sh:14` now passes `--no-dry-run` for `live`.
2. **1 to 4 armed PRs wait forever. FIXED in 7761811; size setting in cffaab5.** Run: one PR, four PRs and PRs that arrive one by one all land. Left over: `max_batch_size` (`github/config.rs:33`) is ignored on the first tick, and the wait time is not a setting.
3. **Shadow never reaches a decision. PARTLY in 7761811 and 13d3e75.** Run: in `pr_suffix` mode, with a branch that names exactly the PRs coalesce batched, it journals the right decision and writes nothing. In every other case it does not:
   - A queue that names branches another way, for example a run id and a counter, is never seen, and the batch stays in Forming.
   - Coalesce must have formed the same batch itself. Once the two queues split PRs differently, shadow waits forever.
   - See item 36 for the cases where it judges the wrong run.
   - Fix: take the PR list from the other queue's run (a manifest file, the merge commits on its branch, or a command hook), and score that batch directly.

## Blame
4. **An unknown tip result counts as "passed on tip". FIXED in cffaab5.** Run: an empty or skipped tip now defers. `job_observation.rs:90` needs an explicit pass. The cost is that job data with no tip result now gives no answer at all, so a tip run matters more.
5. **Failures already red on the tip are added to the PR's own. FIXED in cffaab5.** Run.
6. **The wrong PR is rejected on import evidence alone. NOT FIXED.** Run. Two PRs, only the first touches code the failing test imports: the second, docs-only PR is still rejected as well. `infer_culprit_sets` (`evidence.rs:103`) adds the neighbour, and `replay_outcome.rs:44-64` accepts anyone in the set. Fix: imports may only order the bisect; a reject needs a confirming run.
7. **`log.txt` hides the import evidence. NOT FIXED.** Run. 13d3e75 adds path normalising (`failure_paths.rs:6`), but the replay gives the same scores as before: with the log, 10 of 48 pass and nothing is rejected; with the log removed, 18 pass and 2 are wrong rejects. Fix: add one test with a real log whose paths are relative to the test folder.
8. **One bad input aborts everything. FIXED in f1c4b55 (replay) and 13d3e75 (inside a case).** Run. Left over: a file with a syntax error is skipped without a word (`imports.rs:150`); report it.
9. **Replay is slow. NOT FIXED.** Run. The same case, timed alone: 17.0 s at v0.0.7, 16.5 and 17.9 s at cffaab5, 16.8 and 19.1 s at 13d3e75.

## Writer blockers
10. **Landing sends the wrong SHA. FIXED in f1c4b55.** Run.
11. **A conflicting PR wedges the queue. PARTLY in 7761811.** Run: no crash, and the other PRs land. The conflicting PR is then retried on every tick with no end and is never told; batch 13 after 12 ticks. Fix: remove it, comment once, and take it back when it has a new commit.
12. **CI longer than 60 s. FIXED in f1c4b55 (pass) and 7761811 (fail).** Run.
13. **Removing a PR does not disarm it. FIXED in 13d3e75.** Run on the mock. It uses the GraphQL mutation (`client.rs:178`). Left over (Read): GraphQL reports errors inside a 200 reply, and only the HTTP status is checked.
14. **PR selection is too wide. PARTLY in 13d3e75.** Run: drafts and PRs on another base are left out. Read: open PRs and changed files are paged. Still missing: no approval check, and a PR disarmed during testing is merged (item 37).
15. **The wrong job's log can be read. FIXED in cffaab5.** Run.
16. **No timeouts or retries, and state is on one disk. PARTLY in 7761811 and 13d3e75.** Run: a short GitHub 502 is retried and the batch lands (`github/retry.rs:4`, four tries). `COALESCE_STATE_BACKUP_DIR` can copy the state elsewhere (Read). Still missing: the Depot client has no retry, and neither client has a timeout (`depot/client.rs:31`, `github/client.rs:45`). See item 29.

## Tests and docs
17. **The connector tests mock GitHub behaviour that GitHub does not have. PARTLY in 7761811, cffaab5 and 13d3e75.** Read. The conflict text and the disarm call are now tested. There is still no test of a whole tick against a host that fails part way.
18. **The replay gate counts "defer" as a pass on no-fix cases. PARTLY in 13d3e75.** Run. `deferred_cases` (`failure_replay.rs:307`) counts the cases whose expected answer is defer, not the ones the engine deferred. Doing nothing still scores full marks on no-fix cases. Fix: count what the engine did.
19. **Deleted files and PRs with several commits are not in replay trees. PARTLY in 13d3e75.** Read for both. The same change breaks renames (item 39).

## Found at v0.0.6
20. **The target branch is never checked when a batch fails. PARTLY in 7761811.** Run: with a Depot run on the target tip, the queue stops and nobody is blamed, with 5 and with 10 PRs. With no such run, healthy PRs are still rejected: 4 of 5, or all 10. Fix: if there is no tip result, start a tip run before any blame.
21. **If the tip check times out, it reads as a green tip. FIXED in f1c4b55.** Read.
22. **The scoreboard does not count rejected PRs. PARTLY in 7761811.** Run. It now counts evictions (`replay.rs:100`), but the same PR can be counted twice. Fix: count distinct PRs.

## Found at v0.0.7
23. **A suite that outlasts the poll and then fails crashes every tick. FIXED in 7761811.** Run.
24. **A red target branch stops the queue for good. FIXED in 7761811.** Run. See item 34 for what still stops it.
25. **Landing can merge a commit that no suite tested. PARTLY in 7761811.** Run: a commit pushed during testing is no longer merged. A commit pushed while the batch is being built still is (item 31).
26. **A healthy PR is rejected after one flaky suite. PARTLY in 13d3e75.** Run. With quick suites nobody is evicted, but the PR gets stuck (item 38). With suites that outlast the poll, the healthy PR is still evicted without a test of its own. Fix: when the rerun passes, treat the batch as passed or test the whole batch again, and do not bisect.
27. **A PR that passed alone is still rejected. PARTLY in 7761811.** Run. With quick suites only the real culprit is evicted. With realistic suite times, blame named PR 2 from imports and it was evicted while its own test was still running ("batch 0 blame rejected pull request"); the real culprit, PR 4, was found later. Fix: no eviction until the PR has failed on its own.

## New at 13d3e75
28. **Two batches tested on the same old target land together.** Run, also at cffaab5, with quick and realistic suite times. Ten PRs, PR 2 broken: batch [6 to 10] passed, then [1, 3, 4, 5] passed, both built on the same target SHA, and all nine merged in a row. `invalidate_testing_batches_after_land` (`state.rs:2329`) and the "target branch advanced" rule (`state.rs:953`) only reach batches that are still Testing, not ones already passed. Fix: before the first merge, compare the batch's base SHA with the live target; if it moved, rebuild and test again.
29. **A long GitHub outage or one Depot 502 stops a batch for good.** Run. After four failed tries on GitHub, or one 502 when the suite is started, the command is journalled as deferred and dropped (`command_exec.rs:745-757`). Nothing sends it again; the batch stays Forming or Testing. Whether an error can wait is decided by searching its text (`:659`). Fix: keep deferred commands in the state and send them again on the next tick.
30. **A failed merge call removes a healthy PR.** Run. A 502 that lasts at the landing step evicts that PR and the rest land as a set no suite tested. If the merge worked but the reply was lost, the retry gets a 405 and the merged PR is marked evicted. `dispatch_land_tested` (`command_exec.rs:165`) treats every error as "merge failed". Fix: on any error read the PR again; if merged, go on; if not, stop and keep the batch.
31. **A commit pushed while the batch is built is merged untested.** Run. The heads are saved after the build (`command_exec.rs:766`), so the newer head is recorded as tested. Fix: save the heads first and merge those SHAs.
32. **A conflicting PR is never told.** Run. No comment, no eviction, one more attempt on every tick. Same fix as item 11.
33. **A PR that gets a new commit during testing is evicted in silence.** Run. No comment and no new place in the queue, and the rest land as a set no suite tested. Fix: put it back in the queue, and test the rest again.
34. **Any red test on the target stops everything.** Run. The target was red on one test and the batch failed on another; the culprit was evicted and the whole queue stopped. Fix: stop only when the same test fails on both.
35. **The same PR can be in a batch twice.** Run: `[5, 5]`.
36. **Shadow can judge the wrong run.** Run.
    - A run of PRs 1 to 3 is taken as the result for the batch of 1 to 5. The guard only skips a run with a PR that is not in the batch.
    - `prefix_and_sha` takes any run with the prefix. Another batch's failure made shadow reject PR 2, and later batches used the same run again.
    - With two runs listed, only the first is looked at (`host_view.rs:101`), so the right one can be missed.
    - Fix: need an exact PR set and head SHAs, and use each run once.
37. **A PR disarmed during testing is still merged.** Run. Fix: read the armed state again just before each merge.
38. **A healthy PR that passes after a flake never lands.** Run. It gets a "rejected" comment and loses auto-merge, is batched again with a PR that has already merged (`[5, 2]`), passes, and then sits in ReadyToMerge; nine more ticks and no merge. Fix: drop merged PRs when a batch is formed, and do not comment or disarm before the decision is final.
39. **A renamed file is lost from replay trees.** Run, new in 13d3e75. A PR that renames a module the failing test imports: rejected correctly at cffaab5, "defer" at 13d3e75. `git diff --name-status -M` prints `R100<TAB>old<TAB>new`, and `materialize.rs:117` splits that in two, so the path becomes "old<TAB>new". Fix: drop `-M`, or read three fields.
40. **The CI format gate fails.** Run: `cargo fmt --check` fails at 13d3e75. All 123 tests pass, 1 is ignored.
41. **A shared branch prefix is risky.** Read. The batch branch is deleted before it is created. If the prefix is the one another queue uses, that could delete its branch. Fix: refuse to delete a branch that coalesce did not create.
