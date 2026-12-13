# Dependency-graph blame cases

42 small batches for blame that works on the full dependency graph:

1. **Eliminate** the pull requests that the failed test cannot reach.
2. **Rank** the rest. The ranking orders the bisect.
3. **Decide.** A reject needs a run that isolates the pull request. When everyone is eliminated,
   the answer is a flake or a broken target.

All code, names and logs are invented. The format is that of
[`batch-blame-cases`](../batch-blame-cases/README.md), with three additions:

- `log.txt`: the output of the failed run.
- `answer.json` has a `dag` block. `breaker` lists the cause; two entries mean an interaction.
  `eliminate` lists the pull requests that must go, and `either` those that may go or stay. All
  others must stay. Every breaker must rank in the top `top_k`, and a tie counts against it.
- Cases 09, 10, 24, 27 and 42 are git repos, built by `build-git-repos.sh`. The test runs it when a
  repo is missing.

`observed.solo_on_tip_failed` is the run that isolates the breaker.

## Run

```
cargo test -p coalesce-runner --test dag_blame_corpus -- --nocapture
```

It prints each case's failed checks, then top 1, top 3 and mean rank of the breaker.

| Check | Passes when |
| --- | --- |
| `keep` | everyone outside `eliminate` and `either` survives |
| `eliminate` | everyone in `eliminate` is gone |
| `rank` | each breaker is in the top `top_k` |
| `static` | nobody is rejected when no isolating run is recorded |
| `final` | the replay decision matches the answer |
| `order` | the batch in another order gives the same survivors, scores and decision |
| `culprits` | interactions only: the culprit set is the pair |
| `finish` | the analysis ends within two minutes and does not panic |

`known-failures.json` lists the checks that fail today. The test fails on a new failure, and also
when a listed check starts to pass: remove it from the list then. New blame code plugs in at
`analyse` in `crates/coalesce-runner/tests/dag_blame_corpus.rs`.

## Cases

| Group | Cases |
| --- | --- |
| Depth | 01–04 |
| Many paths, cycles | 05, 06 |
| Hub files | 07, 08 |
| Size | 09, 10 |
| Must not be eliminated | 11–20 |
| Elimination | 21–23 |
| Deletes, moves, re-exports, earlier commits | 24–27 |
| Several projects and languages | 28–31 |
| Interaction | 32 |
| Test-side causes, red target | 33–36 |
| Misleading logs | 37–39 |
| Graph cannot be built | 40, 41 |
| Scale | 42 |

Every tree was run: the tip, the whole batch, the batch without the breaker, and each pull request
alone (17 of the 50 in case 42). All match the keys, except that the failure in case 22 is given and
does not reproduce. Case 30 needs `node_modules` links from a workspace install to run.

## Cases the harness cannot express yet

| Case | What it tests | Eliminate / rank / decide | Change needed |
| --- | --- | --- | --- |
| Two pull requests edit one function | Each is fine alone and they fail together | neither / both in top 2 / interaction | Merge the branches with git instead of copying whole files, and let `file_to_pr_map` hold several owners per file |
| Three pull requests edit one hub file, one breaks a symbol the test uses | Blame by symbol, not by file | none / breaker top 1 / reject after its solo run | The same |
| One renames a file, another edits it under its old name | The edit must follow the rename | neither / both in top 2 / by the solo runs | The same |
| The pair in case 32, run together on the tip | A recorded pair run proves the interaction | unrelated / both in top 2 / reject the later-armed one | A field such as `observed.sets_on_tip_failed` |
| A Rust test over a C library through FFI | `build.rs` and `extern "C"` as edges | unrelated / C change in top 2 / reject after its solo run | `blame_by_imports` takes only `python` and `typescript` |
| A Python and a TypeScript test fail in one batch, for two reasons | One analysis per failure | per failure / each breaker top 1 / reject both | A language per failure instead of per case |

Seven keys in `batch-blame-cases` (01, 02, 04–07 and 12) reject a pull request with no isolating run
on record. That conflicts with step 3, so they need a recorded run or a new answer when it lands.
