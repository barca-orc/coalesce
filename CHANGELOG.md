# Changelog

## 0.0.83 (2026-12-14)

- **Queue:** keep a dependent out of the landing batch for a prerequisite that has already passed in isolation.

## 0.0.82 (2026-12-14)

- **Queue:** let unrelated PRs land past dependency chains blocked by a rejected prerequisite and notify the waiting PRs.

## 0.0.81 (2026-12-14)

- **Queue:** retry an isolated PR after target CI recovers if its original base could not be verified healthy.

## 0.0.80 (2026-12-14)

- **Queue:** passing isolated CI clears graph suspicion unless the same head also failed alone on a verified healthy target. Release these holds when new target or culprit evidence supersedes them.

## 0.0.79 (2026-12-14)

- **Queue:** let passing prerequisites proceed to normal landing CI instead of repeatedly substituting their cached solo probe for a dependent.

## 0.0.78 (2026-12-14)

- **Queue:** resume after a passing target-only recheck at the same commit, even when the host still lists an earlier failure at that SHA.

## 0.0.77 (2026-12-14)

- **Queue:** hold the batches waiting for an inconclusive target check, freeing CI capacity for unrelated PRs.

## 0.0.76 (2026-12-14)

- **CI:** rediscover ordered target CI without a runner restart and explain when batch CI omitted its test-order record.

## 0.0.75 (2026-12-14)

- **Replay:** apply the unambiguous Vitest file match to explicitly failed retry records as well as individual job attempts.

## 0.0.74 (2026-12-14)

- **CI:** opt in to running the failed checks first on diagnostic probes. Full CI remains required to land, and unsupported checks or CI configuration edits use the full suite.

## 0.0.73 (2026-12-14)

- **Queue:** finish running CI after dependency edits and use the result only if the tested merge stack satisfies the current dependencies.

## 0.0.72 (2026-12-14)

- **Queue:** hold a positively ranked PR on its tested head when isolated CI passes after an earlier failure implicated that head.

## 0.0.71 (2026-12-14)

- **Replay:** resolve historical Vitest job attempts recorded with only a file path when the batch identifies a single failing test in that file.

## 0.0.70 (2026-12-14)

- **Queue:** keep confirmed isolated failures across target updates. Recheck only the target, up to two restarts, then hold the PR with a notice explaining how to retry.

## 0.0.69 (2026-12-14)

- **Queue:** probe an unmerged prerequisite before isolating its dependent. When CI confirms the prerequisite as the culprit, its dependents wait for it to land.

## 0.0.68 (2026-12-14)

- **CI:** discover coalesce-ordered-target.yml on the target branch for the active CI provider. An explicit workflow setting still overrides discovery.

## 0.0.67 (2026-12-14)

- **Queue:** keep isolated PRs out of further bisect probes during target validation. Rebuild the isolated test on the new target if the target moves during validation.

## 0.0.66 (2026-12-14)

- **Queue:** detect cycles in host PR dependency declarations before enqueueing. Hold cyclic PRs with one notice and keep unrelated PRs moving.

## 0.0.65 (2026-12-14)

- **Queue:** confirm consecutive failures with one more isolated CI run before checking the target for rejection evidence. A passing confirmation holds the PR without rejection.

## 0.0.64 (2026-12-14)

- **Queue:** retry cancelled isolated CI once. When a rerun cannot confirm a named test failure, explain the hold and include matching failed job names when available.

## 0.0.63 (2026-12-14)

- **CI logs:** retain Vitest project, suite and case names. Different failures in the same file cannot corroborate a live rejection. Historical file-only records remain readable.

## 0.0.62 (2026-12-14)

- **Queue:** continue slower target-only rechecks when target health stays unknown, with one notice after five attempts. Unrelated batches can continue.

## 0.0.61 (2026-12-14)

- **Queue:** warn when ordered target CI is missing and explain the setting in hold comments. Enabling it gives deferred PR heads one fresh validation attempt.

## 0.0.60 (2026-12-14)

- **Queue:** investigate up to ten interaction pairs in initial graph rank order. A five-PR batch can test every dependency-valid pair before holding the unresolved group.

## 0.0.59 (2026-12-14)

- **Queue:** preserve deferred sibling probes after a ranked probe finds a failing partition. If every part passes alone, continue the interaction investigation and hold the pair that reproduces the failure.

## 0.0.58 (2026-12-14)

- **Queue:** wait for pending isolated target validation before landing siblings, then resume landing when a result arrives or expires.

## 0.0.57 (2026-12-14)

- **Queue:** prioritize dependency graph ranking during live multi-PR isolation, including changed lines and symbols from GitHub patches where available. Keep graph-cleared PRs available to fallback probes and require isolated failure evidence for rejection.

## 0.0.56 (2026-12-14)

- **Replay:** report breakers named, wrong PRs named, breakers landed, and CI runs accounted for through a correct identification. Include the same counts for multi-PR batches.

## 0.0.55 (2026-12-14)

- **Queue:** an isolated PR with a failing run needs two distinct passing reruns before landing. If flake verification fails, the PR is held. GitHub PRs can declare same-repository stack dependencies with `Depends-On: #123` in the PR description.

## 0.0.54 (2026-12-14)

- **Queue:** an unknown target check after a first shared-batch failure holds the affected batch and frees its testing slot for unrelated PRs.

## 0.0.53 (2026-12-14)

- **Queue:** after five rechecks of a failing target, post one queue notice and continue target-only checks hourly by default. A passing target check wakes the queue.

## 0.0.52 (2026-12-14)

- **Replay:** count repeated failures of the same Vitest test file as well as pytest node IDs. Job and shard labels do not count as failed tests.

## 0.0.51 (2026-12-14)

- **Queue:** opt-in ordered target validation checks the same tests and observed file order on the target revision. Unavailable results hold the PR and schedule one ordinary retry. A verified reproduction on the target releases the PR for that retry without rejection.

## 0.0.50 (2026-12-14)

- **Queue:** when smaller probes pass but the combined retest fails, try up to six pairs, then hold the failing pair or the unresolved group with one queue comment. Combined CI failures cannot authorize group evictions in the validated queue.

## 0.0.49 (2026-12-14)

- **Queue:** verify that the same named test fails on two runs of the PR alone before rejecting it. Graph links still help rank probes. A passing isolated rerun allows the PR to land.

## 0.0.48 (2026-12-14)

- **CI logs:** read colored pytest and Vitest failures, preserve nested pytest parameters, and recognize CI timestamps, pytest worker prefixes, and Vitest project tags.
- **Attribution:** retain suspects when a failing source path is missing or ambiguous, or when a logged pytest selector does not resolve to a test in the source.

## 0.0.47 (2026-12-14)

- **Replay:** count recorded same-tree reruns and target runs. Cost projections allow a rerun for each failed probe, including probes of PRs the graph cleared. Journal replay reports the total of distinct run IDs and can estimate CI minutes from a supplied rate.

## 0.0.46 (2026-12-14)

- **Queue:** check target CI before bisecting the first shared failure on a revision. Rechecks run target CI alone, and a pass releases held work. The runner schedules at most five rechecks per revision before a new target revision or a confirmed pass resets the count.

## 0.0.45 (2026-12-14)

- **Queue:** record intermittent tests against tested PR heads and hold isolated repeats. A named flake in a shared batch goes through isolation. Repeated named solo failures require two distinct passing target runs before rejection.

## 0.0.44 (2026-12-14)

- **Runner:** retry failed target status reads with backoff within the target run deadline. Batches checking the same revision share the pending target run.

## 0.0.43 (2026-12-14)

- **Queue:** independent tested batches can land past PRs held for target validation while the target is healthy. Closed PRs leave the hold and new heads return to testing without waiting for a target recheck.

## 0.0.42 (2026-12-14)

- **Replay:** require the same named test to fail in distinct attempts. A retry record can list its failed tests in `retry_failed_tests`. Distinct Depot job attempts count when their job key and test ID agree.

## 0.0.41 (2026-12-14)

- **Attribution:** hold an isolated PR cleared by the dependency graph when target CI did not verify the failure in the PR suite’s order. Replay can use an explicit result from the order-matched target run.

## 0.0.40 (2026-12-14)

- **Runner (item 81):** a batch whose same-tree rerun passes now passes: the runner journals `flake_rerun_passed`, records the pass as the PR's isolating run (one-PR batches), and reports `BatchCiPassed`. Nothing is blamed, no target run starts, and the PRs land on the tested revision. Before, the runner reported a transient failure, the target run evicted the healthy PR, and the replay's "retry" started one more run whose result nobody used.

## 0.0.39 (2026-12-14)

- **Blame (item 80, regression from #31):** the graph can no longer overrule a repeated failure. A one-PR batch that failed twice (a failed retry, or two failed attempts; `repeat_failed`), with a target result for the failing tests, rejects its PR even when the graph clears it. The graph only orders probes. The graph-cleared retry now applies only to a single failed run with a known target result; with no target result the decision is to defer (the target run comes first), not retry (variant 10c).
- **Fixtures:** github-issue-replay case 15 is case 12 with `retry_failed: true`; expected: reject 31 (15 cases).

## 0.0.38 (2026-12-14)

- **Replay cost (item 68):** run accounting no longer reads the answer key. It counts what the decision and the engine would start. A deferred multi-PR decision adds the engine's worst-case probes: up to the rank budget alone, then halving down to one suspect, then that suspect alone, over graph survivors (the union across failures) with no solo run yet. It also adds a target run when any failing test has no target result, or when probes will reach a culprit (the engine checks the target before evicting). A deferred one-PR decision adds its target run. New `target_runs` field; `projected_probe_runs` is now a bound.

## 0.0.37 (2026-12-14)

- **Engine (item 38, cost cap):** once our own target run finds the target red on a revision (`target_red_by_run`), that revision stays red. A host "green" report, which comes from an empty tip failure list and may mean no data, no longer lifts the halt; only a recheck (`TargetRecheckDue`) or a new target revision does. A one-PR failure on a revision already known red starts no further target run: the PR is held until the target changes, and nobody is evicted. With 10 PRs and a red target, the audit's live scenario takes 7 runs (it measured 86 at 0.0.29).

## 0.0.36 (2026-12-14)

- **Replay (items 77, 78):** "absent on target" no longer comes from a name that fails to match. A failing test is absent only when its name is a test file (`test_*.py`, `*_test.py`, `*.test.ts`, `*.spec.ts`, ...), no file on the target tree ends with that path (pytest may print it below a project folder), and a PR in the batch adds a file that does. A job name such as `unit (shard 1/4)` or `lint / eslint` was read as a missing test file, so a lone PR was rejected with no target run; a test in a subfolder caused the same, and the other PRs landed.
- **Tests:** `budget_loop_runs_multiple_ticks` uses a 2 s budget; at 250 ms the first tick alone could use the whole budget under load.

## 0.0.35 (2026-12-14)

- **Engine/runner (item 79):** PRs held for a red or unknown target are tried again even if the target revision does not change (its CI may turn green on a re-run). Once `--target-recheck-secs` (default 900) has passed since the latest target run or recheck, the runner journals `target_recheck` and sends `TargetRecheckDue`. The engine then releases the held PRs and lifts the red-target halt. If the target is still red they are held again, so retests stay once per interval, not once per tick (item 70 stays fixed).

## 0.0.34 (2026-12-14)

- **Runner (item 75):** a target run longer than the 60 s poll window is no longer lost. Each target run journals `tip_run_started` (run id, revision, start time). A run still going is deferred and read again on every tick until it finishes. Past `--target-run-limit-secs` (default 1800, well above a typical 3-minute run) its result is unknown: `TipValidationUnknown`, so nobody is evicted and the PR waits for a new target revision. Before, the PR waited forever and the PRs behind it never landed.

## 0.0.33 (2026-12-14)

- **Engine/runner (item 76):** a target run with no usable result evicts nobody. Only a passed target run, or a failed one whose log names its tests, is a target result. A cancelled run, or a failed run whose log names no test (a failed job's name is not a test), sends the new `TipValidationUnknown` event. The PR that failed alone leaves the bisect and waits for a new target revision, without being retested on the same tip, while the rest of the batch continues. Before, an empty list read as "these tests passed on the target" and evicted healthy PRs (1 of 1 and 5 of 5 in the audit).

## 0.0.32 (2026-12-14)

- **Engine (item 74, regression since 0.0.26):** after the bad PR was evicted the queue could stop for good. When a PR was evicted while another probe ran, the next replan still counted it as the last suspect, and `start_probe_batch` pushed it back into `bisect_segments`, so the bisect never ended and new batches never formed. Now an evicted or merged PR leaves every bisect segment, is dropped from the session belief before a replan, and is never re-queued as a probe. The session closes once no segment is left and no probe runs.
- **Tests:** a host-driven engine test (5 PRs, bad PR 1, 2 or 4, with a prior that points at the bad PR and target results answered before CI results, as in the live order) requires the rest to land. It fails without the fix.

## 0.0.31 (2026-12-14)

- **Blame (bar A, one-PR batches):** in a one-PR batch the only failed run is the batch itself. When the graph clears that PR for every failing test, one failure against a target pass cannot tell a flake from a fault, so the decision is to run again (at most once) and reject nobody. Fixes the audit's variants 03a, 03b and 04a, which rejected a harmless PR.
- **Graph:** a recorded solo failure keeps a PR from elimination only in a multi-PR batch; in a one-PR batch that record is the batch run, not a separate run. The graph is sound without solo runs (the `keep_unproven` check).
- **Log:** a quoted bare word that matches a changed file's name (`KeyError: 'light'` vs `docs/light.md`) only orders probes (+20); it no longer keeps a PR the graph cleared.
- **Fixtures:** github-issue-replay adds the three variants as cases 12–14 (14 cases).

## 0.0.30 (2026-12-14)

- **Logs (item 69):** Vitest/Jest summary lines (` FAIL  tests/a.test.ts > suite > name`) now name a failing test (the test file). A pytest id keeps parameters that contain spaces (it runs to the closing `]`, else stops at ` - `). `FAILED`/`ERROR` lines count only at column 0, so a line a test prints is output, not a second failure. Traceback `path:line` locations are no longer used as failing tests when the log has no summary line.

## 0.0.29 (2026-12-14)

- **Blame (bar A, target rule):** the target result is known per failing test. It is known only if the target failed that test (`develop_failed`), passed it (`target_passed`, from job records or a full target run that named other failures), does not have it (`target_absent`), or the whole target run passed. An unrelated red test on the target no longer counts as known; `"target": "failed"` with no test list is unknown.
- **Absent on target:** a failing test whose file is not on the target tree (the batch adds or moves it) is recorded as absent, its own known state, not as passed. Fixture preparation detects it from `base/` or the git base commit.
- **Fixtures:** eight constructed cases whose failing test the PR adds no longer claim `"target": "passed"`; they rely on the absent state. Github cases 09 and 11 (the failing test exists only at a path the target lacks) again expect the lone PR to be rejected, with `at_fault` kept. The DAG `unknown_target` check skips tests the batch adds, which have no target result to withhold.

## 0.0.28 (2026-12-14)

- **Engine (bar A, live eviction):** a PR is evicted only after it failed alone and the target passed the same tests. Every failed one-PR batch or probe, whatever the failure kind and degree of parallelism, now runs the target first (`ValidateTip`). While that run is pending the PR is held (not retested), and nothing built on it may land. Previously probes skipped the target run, so a red target could evict most of a batch.
- **Engine:** the last suspect left by elimination runs alone before any eviction. Previously, after the other probes passed, it was evicted without a run (one flake could evict a healthy PR).
- **Engine:** when a PR's own target run shows the target red, the PR is held until the target revision changes (no new batch and target run on every tick). The red-target halt ends the bisect session once no probe is in flight.
- **Fixtures:** engine scenarios whose PR failed alone now include the target pass that the rule requires before eviction.

## 0.0.27 (2026-12-14)

- **Run loop (fixes a #23 regression):** after one flake, the queue started a CI run on every tick. A batch is now retried at most once: a later retry decision for the same batch is never pending. A decision for a batch that is gone or has passed is skipped (journaled as skipped). The re-decision after an isolating run journals only rejects or lands, never a retry.

## 0.0.26 (2026-12-14)

- **Engine (bar A):** a prior or posterior mass is never enough to evict a PR from a multi-PR set. Where the planner used to evict at `evict_threshold`, it now probes the top suspect alone; only a failed one-PR probe evicts. A graph/log prior can no longer reject anyone without a run.
- **Engine (bar D):** rank-ordered bisect is bounded. After `max_ranked_probes` (default 3) replans in a session, the belief becomes uniform over the PRs not yet cleared, and the session continues by plain halving. A misleading prior costs at most the budget in extra runs, and the bisect always ends.

## 0.0.25 (2026-12-14)

- **Ranking (probe order only):** new hand-set signals; elimination is unchanged.
  - Log: the owner of the innermost frame before an error line (+40); the owner of a module an import error reports missing (+60). On an import-error line the innermost frame is the importer, so it gets no credit.
  - Changes: per file, code lines changed (comments and blank lines ignored), names defined on changed lines, and body edits. A reachable file whose change touches nothing reachable code uses (comment-only, or only new unused names) earns no reachable credit; otherwise +2 per changed code line (up to 10).
  - A changed file that defines a function an error line calls (`where 6 = cost('none')`) earns +30 when its change can affect reachable code.
  - A changed test file that shares a module with the failing test earns reachable credit.
  - Python reads a non-UTF-8 file's imports lossily and still marks the file unparseable.
- **Fixtures:** `prepare_fixture_case` fills the base file list and per-file changes, from `base/` + `prs/` or from git, for suites and replay. Live leaves changes unknown, so scoring is as before there.
- **DAG:** **42/42** pass every check; `known-failures.json` is empty. Breaker top-1 in 34 of 40 ranked cases (was 15), mean rank 1.15.

## 0.0.24 (2026-12-14)

- **Graph (sound without solo runs):** the graph alone now keeps every real breaker in the DAG corpus; it no longer relies on the recorded solo run. New rules, none keyed on names:
  - One import graph over Python, TypeScript and Rust; the closure follows every source file a reachable file names by path, into its own imports, until nothing new appears (a Python test over a TypeScript emitter or a Rust binary).
  - Strings that name Python modules count: `'support.orders'` resolves to its file, and a prefix completed at run time (`'handlers.'`, `f'handlers.{kind}'`) to its package folder.
  - Rust `mod x;` is an edge. TypeScript resolves workspace packages through `package.json` names.
  - An unreadable or unparseable file on the reachable path blocks elimination for that failure (what lies behind it is unknown).
  - A changed test file that imports a non-test module the failing test reaches stays a suspect (shared process state).
  - Only code files are scanned for path strings; a data file that lists paths does not run them.
- **DAG suite:** new checks `keep_unproven` (elimination with solo runs withheld) and `unknown_target` (with the target result withheld, reject and land nobody). **35/42** pass every check (was 26/42).
- **Fixtures:** batch case 06 now expects PR 601 as a suspect (shared module `shop.columns`); its decision is unchanged.

## 0.0.23 (2026-12-14)

- **Live (bar D):** the CI host now records the evidence the reject rule needs. Each run of a one-PR batch with no speculative base journals an `isolating_run` (PR, target revision, passed or failing tests). Each tip check journals a `target_run`. A failure that names no tests, or a run whose retry passed, records nothing.
- **Live:** the live blame case takes solo-on-tip runs and the target result from runs on the current target revision only, so evidence from an older tip is ignored. After each isolating or target run, every failed batch whose latest decision is still a defer is decided again. A changed decision is journaled and applied by the run loop, so a defer leads to a run and then a decision.
- **Run loop:** a later decision for a batch stays pending after an earlier one was applied. Previously any applied decision (even a defer) blocked every later one for that batch.

## 0.0.22 (2026-12-14)

- **Blame (bar A):** when several PRs each failed alone on the same test, every one is rejected. Previously one was picked from a HashMap at random and the other landed. Culprit sets list each solo-failed PR as its own set in arming order, and both decision paths reject every singleton set.
- **Blame (bar A):** a PR lands only when every real failure (not target-red, not flake) has a culprit set that was rejected in full. Otherwise the reject stands and the rest of the batch lands nobody, so it is tested again. Applies to `decide_batch_outcome` and the replay decision.

## 0.0.21 (2026-12-14)

- **Blame (bar A, unknown target):** observations carry an explicit `target` (`unknown` by default, `passed`, `failed`). An empty `develop_failed` no longer means the target passed. With no known target result, the replay decision rejects and lands nobody (a retry may stand); the next step is a target run. Per-job tip records set the target only when every batch failure has an explicit tip `passed`/`failed` (a skipped or missing tip job stays unknown). `observed_depot.json` may carry `target`.
- **Answers:** new `at_fault` field keeps the PR truly at fault when the right decision now is to defer. Rank, breaker-eliminated and run accounting read it before `reject`.
- **Fixtures:** the 42 DAG and 12 batch cases are constructed with a passing base; they now say `"target": "passed"` explicitly. Six github-issue-replay cases with no recorded target result (04, 05, 06, 09, 10, 11) now expect defer, with `at_fault` set to the PR they used to reject. Cases 07 and 08 keep their reject because their job records show an explicit tip pass.

## 0.0.20 (2026-12-14)

- **Replay (cost):** every replayed decision records `runs`: the batch run, a retry run, recorded solo runs (multi-PR batches), and projected probe runs. Every deferred decision costs at least one more run (a target run for a one-PR batch; rank-order solo probes up to the breaker for a multi-PR batch, or every unprobed PR when the breaker was graph-eliminated). Minutes = runs x `replay.json` `ci_minutes_per_run`, or `replay --minutes-per-run`. The report adds `total_runs`, `mean_runs_per_decision`, `total_minutes`, `cases_without_minutes`.

## 0.0.19 (2026-12-14)

- **Replay (flake rule):** a double failure outranks infrastructure text in the log. "Connection refused" and similar strings suggest a flake only when nothing shows the failure repeating: no failed retry (`observed_depot.json` `retry_failed`), fewer than two failed attempts, and no independent solo-on-tip failure in a multi-PR batch. Previously a recorded solo failure made the flake call more likely.

## 0.0.18 (2026-12-14)

- **Graph (soundness):** never graph-eliminate a PR with `solo_on_tip_failed` for that failure; mark syntax-broken sources in `ImportGraph::unparseable` and keep those PRs; score unparseable edits and shared-module fan-in for ranking.
- **Imports:** lexical path normalization for TS edges and re-export (`export * from`) edges; Python absolute imports prefer the source root that contains the importing file (fixes duplicate top-level packages).
- **Graph (no name keys):** removed test-name / path-substring rules (`pin`, `manifest`, `licen`, `states`, `tests/smoke/`, `proxy/`). Off-graph disk reads now come from path literals in reachable sources: existing files/directories, globs (new matching files), and run-time-joined names matched by trailing segments.
- **DAG:** **26/42** pass all checks (was 22/42 on 0.0.17); `keep` cleared for cases 13–20, 26–31, 40–41; case 40 full pipeline passes with partial graphs.
- **Fixtures:** batch case 03 records PR 302 as an off-graph suspect (the ratchet globs and reads every `tests/test_*.py`); its reject/land answer is unchanged.

## 0.0.17 (2026-12-14)

- **Graph:** treat any `*.lock` path as unmodeled (never graph-eliminated); fixes DAG case 11 and similar lock-only breakers.

## 0.0.16 (2026-12-14)

- **DAG harness:** union graph survivors across batch failures; do not refill all PRs when elimination clears everyone.
- **Replay:** log-only overlay no longer overwrites explicit `deterministic: false` flake signals in `case.json`.
- **Fixtures:** correct DAG answers for cases 22 and 36; case 22 marks timing failure non-deterministic; `known-failures` **21/42** pass all checks (was 19/42 on 0.0.15).

## 0.0.15 (2026-12-14)

- **Blame (bar A):** reject only on recorded solo-on-tip failure (or singleton culprit evidence); multi-PR culprit pairs defer rather than reject by PR id or arming index; import neighbour sets no longer imply reject.
- **Graph:** eliminate unreachable suspects only when import closure is complete for the failure; dynamic disk reads (manifest, docs, new test files) keep PRs as suspects without name-based test-file heuristics.
- **Fixtures:** `InvisibleImport::expect_suspect`; twelve-case answers defer when no isolating run is recorded; DAG `known-failures.json` refreshed (18/42 cases pass all checks).
- **Replay:** `--answer-key` errors when the override directory is missing or lacks per-case `answer.json`.

## 0.0.14 (2026-12-13)

- **Blame / graph:** transitive import closure drives PR elimination (unreachable static suspects dropped); hand-weighted suspect ranking with per-PR score reasons for bisect probe order; unmodeled paths (locks, CI config, migrations) and off-graph doc/manifest/shard edits stay suspects; replay reports breaker rank (top-1/top-3/mean), expected isolation vs halving runs, and eliminated-true-breaker count.
- **Replay:** lone graph survivor and pr-pair culprit sets may reject without solo when consistent with evidence; multi-PR batch defers when some failures lack PR linkage (target-red guard).
- **Pipeline:** journal `graph_suspect_rank` lines; `FailurePipelineResult` carries blame rows for metrics.
- **Replay:** `--answer-key` for external answer directories; `replay.json` `confidence` and `accept_either_reject`; infra log strings no longer flake when both attempts failed; order-dependent target-red + tests-only PRs defer reject; `sanitize_batch_outcome` keeps reject/land/retry disjoint.
- **DAG blame corpus:** 42-case `tests/fixtures/dag-blame-cases` harness (`dag_blame_corpus`); `analyse()` uses graph elimination/rank; `known-failures.json` gates CI while scores improve (top-1 breaker rank on graph-path cases).

## 0.0.13 (2026-12-13)

- **Blame:** solo-on-tip = batch failed and tip job passed (skipped/unknown no longer count as passed); pytest param ids match only when exactly one side has `[param]`; log stem blame limited to single-PR batches and slash paths in quotes; multi-PR reject requires culprit-set membership unless solo-on-tip confirms.
- **Shadow:** `merge_commit_prs` / `prefix_and_sha` use merge-commit PR lists only (no run-id parsed as PR suffix); missing batch branch on GitHub returns empty PR list instead of crashing the tick.
- **Writer:** one tree-conflict comment per PR (`tree_conflict_notified`); dedupe PRs at batch start; clear notify flag on re-enqueue.
- **Fixture:** `08-one-pr-tip-unknown/tip_jobs.json` models post-tip-validation scoring.
- **Docs:** remove private corpus home path from public audit crosswalk.

## 0.0.12 (2026-12-13)

- **Writer:** skip landed/terminal PRs in merge stack and flake retries; tree-conflict re-queue posts `NotifyUser` (no disarm); land only armed PRs; dequeue when journaled PR head drifts before CI poll.
- **GitHub / Depot:** 120s HTTP client timeouts; GraphQL checks `errors` on 200 responses; batch ref recreate only deletes refs under `batch_ref_prefix`.
- **Target red / tip validation:** `pytest_node_ids_match` for batch vs tip failure overlap (`BrokenBase`, engine tip validation).
- **Replay:** `deferred_cases` counts engine `Defer` outcomes, not expected answers.
- **CI:** clippy/fmt clean (engine, parser-python, blame, connectors, runner).

## 0.0.11 (2026-12-13)

- **Writer / land safety:** store `tested_base_revision` per batch; invalidate passed batches and block land when the target tip moves; journal PR heads at `StartBatch` (before speculative merge) and merge using that snapshot; recover transient merge failures and already-merged PRs instead of evicting.
- **Tick survival:** persist deferred commands in the journal (`command_deferred`) and replay on the next drain; re-poll CI after `ci_poll_deferred` while a batch is still testing.
- **Shadow:** reconcile host batch runs only when observed PR set exactly matches engine batch members; `merge_commit_prs` mode reads PR lists from batch-branch merge commits (run-id refs); journal `shadow_depot_run_scored` avoids reusing Depot runs.
- **Depot:** retry transient HTTP failures on RPC (502/503/504/429).
- **Replay trees:** drop `diff-tree -M` so rename lines parse correctly; apply full `base..head` commit range; import targets for deleted modules; pytest `[param]` node id matching for solo-on-tip jobs.
- **Blame replay:** defer multi-PR rejects when some failures have no import link (target-red guard); infrastructure flakes from CI logs; log path/stem attribution; solo-on-tip without import only retries on flake; pytest `[param]` jobs; tip `skipped` treated as pending target confirmation for single-PR replay.
- **Corpus:** `tests/fixtures/github-issue-replay` (11 cases from GitHub issues #1–#9), gated in CI via `github_issues_replay_corpus_matches_answers`.
- Docs: `docs/audit-feedback-v0.0.10-full.md` (post-0.0.10 re-audit).

## 0.0.10 (2026-12-13)

- **Shadow:** `observe_batch_ref_mode` (`exact_batch_id`, `prefix_and_sha`, `pr_suffix`) and PR list from legacy ref suffix; subset PR guard on reconcile unchanged.
- **GitHub:** GraphQL `disablePullRequestAutoMerge`; paginated open PRs (base branch, non-draft) and PR files; HTTP retry on 5xx/429.
- **Blame / replay:** normalize failure paths against Python roots; file-tree index for import blame; skip syntax-broken Python files; git materialize deletes + multi-commit `pr_commit_sequences`; defer outcomes scored separately in corpus report.
- **Engine:** `BatchFlakeRetry` clears bisect and re-runs CI after flake decision on a failed batch; stores `last_batch_test_revision`.
- **State:** optional `COALESCE_STATE_BACKUP_DIR` mirrors snapshot/journal/host after CAS save.

## 0.0.9 (2026-12-13)

- **Blame replay:** tip job status must be explicitly `passed`/`success` for solo-on-tip; strip tip-red failures from solo lists; `Unknown` + import-only rejects require solo confirmation (pr-pair / invisible culprits unchanged).
- **Runner:** apply only the latest `batch_outcome_decision` per batch; skip failure observe / fixture journal on `BrokenBase`; reconcile host suite only when observed PRs ⊆ engine batch (shadow cross-queue guard).
- **Depot:** `fetch_run_log` concatenates all failed job logs (not first finished job).
- **GitHub:** optional `max_batch_size` in config (sync-host writes snapshot); branch create retries after 422; `run-queue-local.sh live` passes `--no-dry-run`.

## 0.0.8 (2026-12-13)

- **Tick survival:** parse `COALESCE_TREE_CONFLICT` inside `vcs:` errors; delete batch ref before recreate; defer 502/503/504/429/timeouts via `command_dispatch_deferred` / `ci_poll_deferred` instead of aborting the run loop.
- **Develop red:** `BrokenBase` only when journaled `tip_failed` test ids overlap batch failures (not check-name vs test-id); set `target_branch_red` on halt so `TargetBranchHealth { red: false }` can clear the halt.
- **Land tested head:** journal `batch_pr_heads` at `BatchRevisionReady`; `LandTestedRevision` merges per-PR heads from the journal (reject if head moved).
- **Shadow host:** normalize `depot_run_id` to `depot-run-*` in host view so failure observe sees runs.
- **Scoreboard:** count `pr_evicted` journal lines (not decision `reject` array length).
- **Formation:** emit `FormationDeadlineElapsed { force_partial: true }` at the start of each tick so sub-minimum batches can start.
- Docs: `docs/audit-feedback-v0.0.7-full.md` (post-0.0.7 re-audit).

## 0.0.7 (2026-12-13)

- **CI in-flight:** reuse journaled run id; poll timeout / still-running → `ci_poll_deferred` with no reject (no new suite per tick).
- **Develop red:** tip check pending defers blame; overlapping target-branch failures → `BrokenBase` (halt, no PR rejects).
- **Land:** merge API uses PR head SHA (not batch tree SHA).
- **Merge conflict:** drop the conflicting PR (409 only); 5xx propagate; clear `start_dispatched` on tree conflict retry.
- **Shadow observe:** resolve Depot runs by batch branch when revision unknown; journal `prs_rejected` on scoreboard.
- **Replay:** per-case errors collected instead of aborting whole corpus.
- Docs: full audit feedback at `docs/audit-feedback-v0.0.6-full.md`.

## 0.0.6 (2026-12-12)

- **Shadow:** `--shadow` / `--shadow-simulate` win over default dry-run; observe mode synthesizes host-backed `StartBatch`/`RunCi` outcomes and journals blame decisions without GitHub/Depot writes.
- **Writer:** speculative merge conflicts emit `BatchTreeConflict` instead of aborting the tick; Depot CI poll timeout returns transient failure (matches GitHub Actions) instead of hard error.
- **Blame:** tighten `Unknown` reject confirmation (import blame + culprit sets); `--no-dry-run` for live queue mode.
- **Replay:** invalid `observed_jobs.json` surfaces as per-case corpus error.

## 0.0.5 (2026-12-12)

- Runner CLI: journal `coalesce replay --format markdown`, `--compare-before` / `--compare-after` scoreboard delta; richer shadow scoreboard tallies; `coalesce doctor` checks local config/journal; queue workflow appends markdown to `GITHUB_STEP_SUMMARY`.
- C13 prod layout: `tests/fixtures/failure-replay-corpus/cases` smoke + `scripts/import-batch-blame-case-to-prod-corpus.sh` and `scripts/compare-scoreboards.sh`.
- Eight-of-ten gates: `scripts/verify-eight-of-ten.sh`, CI C13/fuzz harness, `depot-smoke` workflow, release-tag on `ubuntu-latest`.

## 0.0.4 (2026-12-12)

- Replay: `decide_with_replay_rules` (single-PR no-defer, import-only reject guard, deferred bisect simulation), `observed_jobs.json` / `tip_jobs.json` overlays, git materialize (`materialize.git_repo` + SHAs), `no_fix` scoring without requiring `land`/`retry`.
- Live path: `EngineCommand::RunTipChecks` + `TipValidationComplete` for solo unknown failures (`EngineConfig::solo_unknown_tip_validation`, default on for serial queues); Depot `trigger_tip_check`; single-PR attribution bundle.

## 0.0.3 (2026-12-12)

- Python import graph: discover package roots (`pyproject.toml` / `pytest.ini` / `conftest.py`), resolve packages and `from pkg import submodule`, link `conftest.py` ancestors to tests.
- Docs: batch-blame replay corpus improvements backlog ([`docs/replay-corpus-improvements.md`](docs/replay-corpus-improvements.md)).

## 0.0.2 (2026-12-12)

- Apply `cargo fmt` across the workspace (Depot CI gate).
- Barca-style Depot CI (`.depot/workflows/ci.yml`, rust cache actions) and GitHub release builds.

## 0.0.1 (2026-12-12)

- Initial public merge-queue engine and dogfooding wiring for **barca-orc/coalesce**.
