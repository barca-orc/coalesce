use coalesce_runner::failure_replay::{
    replay_failure_case, replay_failure_corpus, FailureReplayConfig,
};
use std::path::PathBuf;

fn blame_fixtures_cases() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/batch-blame-cases/cases")
}

fn prod_replay_corpus_cases() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/failure-replay-corpus/cases")
}

fn github_issue_replay_corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/github-issue-replay")
}

fn ensure_github_issue_git_fixtures(corpus: &std::path::Path) {
    let script = corpus.join("build-git-repos.sh");
    if !script.is_file() {
        return;
    }
    let need = [
        "09-renamed-test-file",
        "10-deleted-module",
        "11-two-commit-pr",
    ]
    .iter()
    .any(|id| !corpus.join(id).join("repo").is_dir());
    if !need {
        return;
    }
    let status = std::process::Command::new("sh")
        .arg("build-git-repos.sh")
        .current_dir(corpus)
        .status()
        .expect("spawn build-git-repos.sh");
    assert!(status.success(), "build-git-repos.sh failed");
}

#[test]
fn twelve_blame_fixtures_match_answer_keys() {
    let report = replay_failure_corpus(&blame_fixtures_cases(), &FailureReplayConfig::default())
        .expect("replay");
    assert_eq!(report.cases_run, 12, "expected 12 batch-blame cases");
    assert_eq!(
        report.failed,
        0,
        "mismatches: {:?}",
        report
            .results
            .iter()
            .filter(|r| !r.matches_answer)
            .map(|r| (&r.id, &r.reject, &r.expected_reject))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.no_fix_violations, 0);
    let no_fix_rows: Vec<_> = report.results.iter().filter(|r| r.no_fix).collect();
    assert!(
        no_fix_rows.iter().all(|r| r.reject.is_empty()),
        "no_fix cases must not reject: {:?}",
        no_fix_rows
    );
}

#[test]
fn github_issues_replay_corpus_matches_answers() {
    let corpus = github_issue_replay_corpus();
    ensure_github_issue_git_fixtures(&corpus);
    let report = replay_failure_corpus(&corpus, &FailureReplayConfig::default()).expect("replay");
    assert_eq!(
        report.cases_run, 16,
        "expected 16 GitHub issue replay cases"
    );
    assert_eq!(
        report.failed,
        0,
        "mismatches: {:?}",
        report
            .results
            .iter()
            .filter(|r| !r.matches_answer)
            .map(|r| (&r.id, &r.reject, &r.expected_reject))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.no_fix_violations, 0);
}

#[test]
fn a_recorded_batch_rerun_and_two_target_runs_contribute_to_minutes() {
    let case = github_issue_replay_corpus().join("15-one-pr-assertion-failed-twice");
    let report = replay_failure_case(
        &case,
        &FailureReplayConfig {
            minutes_per_run: Some(5.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(report.matches_answer);
    assert_eq!(report.runs.recorded_retry_runs, 1);
    assert_eq!(report.runs.recorded_target_runs, 2);
    assert_eq!(report.runs.total_runs, 4);
    assert_eq!(report.runs.minutes, Some(20.0));
}

#[test]
fn prod_failure_replay_corpus_layout_passes() {
    let cases = prod_replay_corpus_cases();
    if !cases.is_dir() {
        return;
    }
    let report =
        replay_failure_corpus(&cases, &FailureReplayConfig::default()).expect("prod corpus replay");
    assert_eq!(report.failed, 0, "prod corpus mismatches: {:?}", report);
    assert_eq!(report.no_fix_violations, 0);
}
