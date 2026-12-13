use coalesce_runner::failure_replay::replay_failure_corpus;
use std::path::PathBuf;

fn blame_fixtures_cases() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/batch-blame-cases/cases")
}

fn prod_replay_corpus_cases() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/failure-replay-corpus/cases")
}

fn github_issue_replay_corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/github-issue-replay")
}

#[test]
fn twelve_blame_fixtures_match_answer_keys() {
    let report = replay_failure_corpus(&blame_fixtures_cases()).expect("replay");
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
    let report = replay_failure_corpus(&github_issue_replay_corpus()).expect("replay");
    assert_eq!(report.cases_run, 11, "expected 11 GitHub issue replay cases");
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
fn prod_failure_replay_corpus_layout_passes() {
    let cases = prod_replay_corpus_cases();
    if !cases.is_dir() {
        return;
    }
    let report = replay_failure_corpus(&cases).expect("prod corpus replay");
    assert_eq!(report.failed, 0, "prod corpus mismatches: {:?}", report);
    assert_eq!(report.no_fix_violations, 0);
}
