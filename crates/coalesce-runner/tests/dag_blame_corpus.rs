//! Runs `tests/fixtures/dag-blame-cases` and compares the result with `known-failures.json`.
//! `analyse` is the one place that calls graph elimination and hand-weighted ranking.

use coalesce_blame::{
    apply_log_to_blame_ranks, blame_by_imports, materialize_batch_tree, prepare_fixture_case,
    BatchBlameCase,
};
use coalesce_runner::failure_pipeline::run_failure_pipeline_on_case;
use coalesce_runner::failure_replay::{
    discover_corpus_cases, replay_failure_case, FailureReplayConfig,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

/// Far above what any case needs. It catches a walk that never ends or counts paths one by one.
const TIME_LIMIT: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
struct Answer {
    dag: DagAnswer,
}

#[derive(Clone, Deserialize)]
struct DagAnswer {
    /// The pull requests that cause the failure. Two or more mean an interaction.
    breaker: BTreeSet<u64>,
    /// The failed test cannot reach these, and nothing else links them to it.
    eliminate: BTreeSet<u64>,
    /// These may be eliminated or kept.
    #[serde(default)]
    either: BTreeSet<u64>,
    /// Every breaker must rank this high or higher. A tie counts against the breaker.
    top_k: Option<usize>,
}

struct Analysis {
    survivors: BTreeSet<u64>,
    /// One score per pull request, higher is more suspect.
    scores: BTreeMap<u64, f64>,
}

fn prepare_case(case_dir: &Path, mut case: BatchBlameCase) -> BatchBlameCase {
    prepare_fixture_case(case_dir, &mut case);
    case.observed.log_excerpt = fs::read_to_string(case_dir.join("log.txt")).unwrap_or_default();
    case.observed.deterministic = Some(true);
    case
}

/// Graph eliminate → rank (survivors unioned across batch failures; scores = max per PR).
fn analyse(tree: &Path, case_dir: &Path, case: &BatchBlameCase) -> Result<Analysis, String> {
    let mut blamed = blame_by_imports(tree, case).map_err(|e| e.to_string())?;
    apply_log_to_blame_ranks(tree, case, &mut blamed, &case.observed.log_excerpt)
        .map_err(|e| e.to_string())?;
    if blamed.is_empty() {
        return Err("no blame rows".into());
    }
    let mut survivors: BTreeSet<u64> = BTreeSet::new();
    let mut scores: BTreeMap<u64, f64> = case.arming_order.iter().map(|pr| (*pr, 0.0)).collect();
    for row in &blamed {
        survivors.extend(row.implicated_prs.iter().copied());
        for d in &row.rank_details {
            scores
                .entry(d.pr)
                .and_modify(|s| {
                    if d.score > *s {
                        *s = d.score;
                    }
                })
                .or_insert(d.score);
        }
    }
    let _ = case_dir;
    Ok(Analysis { survivors, scores })
}

#[derive(Default)]
struct CaseResult {
    failed: BTreeSet<String>,
    /// Place of the best-placed breaker, from 1.
    rank: Option<usize>,
}

fn check_case(case_dir: &Path) -> CaseResult {
    let read = |name: &str| fs::read_to_string(case_dir.join(name)).expect(name);
    let case: BatchBlameCase = serde_json::from_str(&read("case.json")).expect("case.json");
    let dag = serde_json::from_str::<Answer>(&read("answer.json"))
        .expect("answer.json")
        .dag;
    let case = prepare_case(case_dir, case);
    let tmp = tempfile::tempdir().expect("tempdir");
    materialize_batch_tree(case_dir, &case, tmp.path()).expect("build the batch tree");

    let mut out = CaseResult::default();
    let mut check = |name: &str, ok: bool| {
        if !ok {
            out.failed.insert(name.to_string());
        }
    };

    let analysis = analyse(tmp.path(), case_dir, &case);
    if let Ok(a) = &analysis {
        let gone = |pr: &u64| !a.survivors.contains(pr);
        let must_stay = |pr: &&u64| !dag.eliminate.contains(*pr) && !dag.either.contains(*pr);
        check(
            "keep",
            !case.arming_order.iter().filter(must_stay).any(gone),
        );
        check("eliminate", dag.eliminate.iter().all(gone));
        let ahead = |breaker: &u64| {
            let others = a.scores.iter().filter(|(pr, _)| !dag.breaker.contains(pr));
            others.filter(|(_, s)| **s >= a.scores[breaker]).count()
        };
        out.rank = dag.breaker.iter().map(|b| ahead(b) + 1).min();
        if let Some(top_k) = dag.top_k {
            let worst = dag.breaker.iter().map(ahead).max().unwrap_or(0);
            check("rank", worst + dag.breaker.len() <= top_k);
        }
    } else {
        for name in ["keep", "eliminate", "rank"] {
            check(name, false);
        }
    }

    let mut unproven = case.clone();
    unproven.observed.solo_on_tip_failed.clear();
    // With no recorded target result, the batch failure may be the target's own: decide nothing.
    // (A test the batch adds has no target result to withhold.)
    if case.observed.develop_failed.is_empty() && case.observed.target_absent.is_empty() {
        let mut no_target = case.clone();
        no_target.observed.target = coalesce_blame::TargetResult::Unknown;
        no_target.observed.target_passed.clear();
        check(
            "unknown_target",
            run_failure_pipeline_on_case(tmp.path(), no_target)
                .is_ok_and(|p| p.decision.reject.is_empty() && p.decision.land.is_empty()),
        );
    }
    // Live, the first decision comes before any solo run: the graph alone must keep the breaker.
    let must_stay = |pr: &&u64| !dag.eliminate.contains(*pr) && !dag.either.contains(*pr);
    check(
        "keep_unproven",
        analyse(tmp.path(), case_dir, &unproven).is_ok_and(|a| {
            !case
                .arming_order
                .iter()
                .filter(must_stay)
                .any(|pr| !a.survivors.contains(pr))
        }),
    );
    let decision = run_failure_pipeline_on_case(tmp.path(), unproven);
    check(
        "static",
        decision.is_ok_and(|p| p.decision.reject.is_empty()),
    );

    let replay_cfg = FailureReplayConfig::default();
    let row = replay_failure_case(case_dir, &replay_cfg);
    check("final", row.is_ok_and(|r| r.matches_answer));

    if dag.breaker.len() > 1 {
        let want = vec![dag.breaker.iter().copied().collect::<Vec<_>>()];
        let pipeline = run_failure_pipeline_on_case(tmp.path(), case.clone());
        let same = |p: coalesce_runner::failure_pipeline::FailurePipelineResult| {
            p.analyses.iter().all(|a| a.culprit_sets == want)
        };
        check("culprits", pipeline.is_ok_and(same));
    }

    let views: BTreeSet<String> = orders(case.prs.len())
        .iter()
        .map(|order| view(tmp.path(), case_dir, &case, order))
        .collect();
    check("order", analysis.is_ok() && views.len() == 1);
    out
}

fn view(tree: &Path, case_dir: &Path, case: &BatchBlameCase, order: &[usize]) -> String {
    let mut case = case.clone();
    case.prs = order.iter().map(|i| case.prs[*i].clone()).collect();
    case.arming_order = case.prs.iter().map(|p| p.number).collect();
    let analysis = analyse(tree, case_dir, &case).map(|a| {
        let scores = a.scores.iter().map(|(pr, s)| format!("{pr}={s:.6}"));
        (a.survivors, scores.collect::<Vec<_>>())
    });
    let decision = run_failure_pipeline_on_case(tree, case).map(|p| {
        let land: BTreeSet<u64> = p.decision.land.into_iter().collect();
        let reject: BTreeSet<u64> = p.decision.reject.into_iter().collect();
        (reject, land, p.decision.retry)
    });
    format!("{analysis:?} {:?}", decision.map_err(|e| e.to_string()))
}

fn orders(n: usize) -> Vec<Vec<usize>> {
    let given: Vec<usize> = (0..n).collect();
    if n > 4 {
        let rotated = |k: usize| [&given[k..], &given[..k]].concat();
        let reversed = given.iter().rev().copied().collect();
        return vec![rotated(0), reversed, rotated(n / 3), rotated(n / 2)];
    }
    let mut all = vec![vec![]];
    for item in given {
        let insert = |order: &Vec<usize>| {
            let order = order.clone();
            (0..=order.len()).map(move |at| {
                let mut longer = order.clone();
                longer.insert(at, item);
                longer
            })
        };
        all = all.iter().flat_map(insert).collect();
    }
    all
}

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/dag-blame-cases")
}

fn build_git_cases(cases: &[PathBuf]) {
    let missing = |dir: &PathBuf| !dir.join("base").is_dir() && !dir.join("repo").is_dir();
    if cases.iter().any(missing) {
        let status = Command::new("sh")
            .arg("build-git-repos.sh")
            .current_dir(corpus())
            .status()
            .expect("spawn build-git-repos.sh");
        assert!(status.success(), "build-git-repos.sh failed");
    }
}

#[test]
fn dag_blame_cases_match_the_known_failures() {
    let cases = discover_corpus_cases(&corpus()).expect("cases");
    build_git_cases(&cases);

    let mut actual: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut ranks = Vec::new();
    for dir in &cases {
        let id = dir.file_name().expect("name").to_string_lossy().to_string();
        let (send, receive) = mpsc::channel();
        let case_dir = dir.clone();
        std::thread::spawn(move || send.send(check_case(&case_dir)));
        let result = receive
            .recv_timeout(TIME_LIMIT)
            .unwrap_or_else(|_| CaseResult {
                failed: BTreeSet::from(["finish".to_string()]),
                rank: None,
            });
        println!("{id}: rank {:?}, fails {:?}", result.rank, result.failed);
        ranks.extend(result.rank);
        if !result.failed.is_empty() {
            actual.insert(id, result.failed);
        }
    }
    let within = |k: usize| ranks.iter().filter(|r| **r <= k).count();
    println!(
        "{} cases, {} pass every check. Breaker ranked in {}: top 1 {}, top 3 {}, mean rank {:.2}",
        cases.len(),
        cases.len() - actual.len(),
        ranks.len(),
        within(1),
        within(3),
        ranks.iter().sum::<usize>() as f64 / ranks.len().max(1) as f64,
    );

    let list = fs::read_to_string(corpus().join("known-failures.json")).expect("known failures");
    let known: BTreeMap<String, BTreeSet<String>> = serde_json::from_str(&list).expect("json");
    let pairs = |map: &BTreeMap<String, BTreeSet<String>>| -> BTreeSet<String> {
        let names = |(id, checks): (&String, &BTreeSet<String>)| {
            let id = id.clone();
            checks.clone().into_iter().map(move |c| format!("{id} {c}"))
        };
        map.iter().flat_map(names).collect()
    };
    let (actual, known) = (pairs(&actual), pairs(&known));
    let new: Vec<_> = actual.difference(&known).collect();
    let fixed: Vec<_> = known.difference(&actual).collect();
    assert!(
        new.is_empty() && fixed.is_empty(),
        "new failures: {new:#?}\nnow pass, remove from known-failures.json: {fixed:#?}"
    );
}
