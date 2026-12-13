# coalesce feedback (re-audited at v0.0.6, 5196b4a)

Earlier audits: v0.0.4 and v0.0.5 (c3e6fc2). Line numbers are v0.0.6. "Run" = seen in a run; "Read" = from the code only. Writer and shadow tests used a mock GitHub and Depot server that follows GitHub's documented rules.

**Status at 5196b4a: 1 fixed, 3 partly, 15 not.** Not ready for shadow. Not ready to write.

## Fix first
1. A CI run over 60 s rejects every PR (item 12). New in 0.0.6.
2. A failure already on the target branch rejects every PR, because the tip is never checked (item 20).
3. Landing sends the wrong SHA, so nothing can land and the PR at the head is dropped (item 10).
4. Shadow never reaches a decision (item 3).

## Shadow blockers
1. **Every run is a dry run. FIXED in 5196b4a.** Run. `--shadow` and `--shadow-simulate` now win over the default, and `--no-dry-run` gives live. Left over: `scripts/run-queue-local.sh:14` still passes nothing for `live`, so that script is still a dry run.
2. **1 to 4 armed PRs wait forever. NOT FIXED.** Run. The batch size of 5 is hard-coded (`coalesce-engine/src/state.rs:82`, used at `run_loop.rs:275`) and the runner never sends `FormationDeadlineElapsed` or `FlushBatchFormation`. Fix: put batch size and wait time in config, and send the deadline event each tick.
3. **Shadow never reaches a decision. NOT FIXED.** Run: 5 PRs, 3 ticks, with a failed run from the other queue visible; the batch stays in Forming and no outcome is journalled. `command_exec.rs:24` makes up outcomes only from a host row that has this engine's batch id and a revision. `host_view.rs:125` needs the same batch id in the branch name and the exact SHA, and a forming batch has no SHA. The new test passes because it starts from a batch already in Testing and a hand-made host row. Fix: read the other queue's runs, take the PR list and SHA from them, and score those batches. Add a test that starts from an empty state directory. `--shadow-simulate` does decide, but it creates branches and starts CI on the host.

## Blame
4. **An unknown tip result counts as "passed on tip". NOT FIXED.** Run. `job_observation.rs:74` uses `!is_failed(tip)`, so empty or skipped blames the PR. Fix: require an explicit `passed`; otherwise ask for a tip run.
5. **Failures already red on the tip are added to the PR's own failures. NOT FIXED.** Run. `job_observation.rs:78`. Fix: subtract them.
6. **The wrong PR is rejected on import evidence alone. NOT FIXED.** Run. Two PRs, only the first touches code the failing test imports: the second, docs-only PR is rejected. The new check for `Unknown` in `replay_outcome.rs:31` does not help, because an earlier line accepts any PR in a culprit set, and `infer_culprit_sets` (`evidence.rs:103`) still adds the neighbour to that set. Fix: imports may only order the bisect; a reject needs a confirming run.
7. **`log.txt` hides the import evidence. NOT FIXED.** Run. `overlay_production_observation` (`failure_replay.rs:176`) replaces repo-relative test paths with paths relative to the test folder, which match no file. Fix: resolve log paths against the source roots, and keep the original path if that fails.
8. **One bad input aborts everything. PARTLY in 5196b4a.** Run. The error now names the bad file, but one bad case still panics the whole corpus replay (`main.rs:345`), and so does one Python file with a syntax error. The changelog calls this a per-case error; it is not. Fix: skip and report that file or case.
9. **Replay is slow. NOT FIXED.** Run. 43 s mean and 65 s at most per case, with four running at once (54 s and 88 s at v0.0.4, on a busier machine), nearly all in file-existence checks. Fix: index the tree once.

## Writer blockers
10. **Landing sends the wrong SHA. NOT FIXED.** Run. `github/client.rs:232` sends the batch commit as `sha`; GitHub expects the PR head, so each merge returns 409. The engine then rejects the first PR in the batch, and the other four wait in a new batch that never starts (item 2). Fix: send the PR head, and check that the base has not moved and that the landed tree equals the tested tree.
11. **A conflicting PR wedges the queue. PARTLY in 5196b4a.** Run. The tick no longer crashes, but the queue still stops for good: 8 ticks, 6 PRs, no further host call after the conflict. `batch_tree_conflict` (`state.rs:2352`) calls `emit_start_batch`, which returns at once because `start_dispatched` is still true (`state.rs:2507`). Also, `coalesce-effects/src/lib.rs:69` always drops the last PR, not the one that conflicts (PR 3 conflicted, PR 5 was dropped). Fix: return the conflicting PR from the merge call, clear `start_dispatched`, and reset the batch branch before the retry, since creating it again gives 422.
12. **CI longer than 60 s. PARTLY in 5196b4a, and now worse in effect.** Run. The tick no longer crashes. The timeout (`depot/mod.rs:83`, 240 x 250 ms) is now a batch failure, so the engine starts a new suite for each half of the batch and then rejects each PR with a public comment "rejected — Depot CI poll timeout". One tick with healthy, still-running CI: 6 suites started in 6 minutes and 3 of 5 PRs rejected. Fix: "still running" is not a result; save the run id and poll again on the next tick.
13. **Removing a PR does not disarm it. NOT FIXED.** Run on the mock. `DELETE /pulls/{n}/merge` (`client.rs:206`) is not a GitHub endpoint and the 404 is taken as success. Fix: use the GraphQL `disablePullRequestAutoMerge` mutation.
14. **PR selection is too wide. NOT FIXED.** Read. `client.rs:277`: one page of 100, and no check of base branch, draft or approval; disarmed or closed PRs and new head commits are not noticed. Fix: page, filter, and dequeue on change.
15. **The wrong job's log can be read. NOT FIXED.** Run. `depot/mod.rs:109` takes the first job that failed or finished. With a passing lint job listed before the failed test job, the failure list is empty and no culprit is named. Fix: take failed jobs only, and all of them.
16. **No timeouts, retries or rate-limit handling, and state is on one disk. NOT FIXED.** Read; one part run: a single 502 on a merge call is now treated as a merge conflict, which drops a PR and stops the queue as in item 11. Fix: retry on 5xx and 429, treat only a 409 as a conflict, and keep state somewhere that survives the runner.

## Tests and docs
17. **The connector tests mock GitHub behaviour that GitHub does not have (items 10 and 13). NOT FIXED.** Test against a throwaway repo.
18. **The replay gate counts "defer" as a pass on no-fix cases. NOT FIXED.** Doing nothing scores full marks there. Report defers separately.
19. **Deleted files and PRs with several commits are not represented in replay trees. NOT FIXED.** Read.

## New at this check
20. **The target branch is never checked when a batch fails.** Run. With the same test failing on the target branch, the engine rejects PRs one after another, each with a public "rejected" comment (4 of 5 in one tick), and starts 16 suites, none of them on the target branch. `state.rs:1605` allows a tip check only for a batch of one that is not a bisect probe, but batches start at five and every later batch is a probe. `host_view.rs:32` always reports no tip failures. Not new in 0.0.6, but live mode can now reach it. Fix: run the failing job on the target branch before any reject, and stop the queue if it fails there too.
21. **If the tip check times out, it reads as a green tip.** Read. `dispatch_run_tip_checks` (`command_exec.rs:411`) maps every status except failed and cancelled to "no tip failures", so a tip run over 60 s blames the PR. Fix: no tip result means no reject.
22. **The engine rejects PRs its own classifier would not.** Run. The journalled decision is `reject: []`, but the PR is still rejected at the end of the bisect. The scoreboard counts decisions and has no count of rejected PRs, so these do not show. Fix: score what the engine did to each PR.
