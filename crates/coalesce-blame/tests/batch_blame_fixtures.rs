use coalesce_attribution::AttributionConfig;
use coalesce_blame::{
    analyses_from_blame, analyze_batch_from_blame, base_fixture_files,
    belief_from_import_implication, blame_by_imports, decide_with_replay_rules, first_probe_prs,
    materialize_batch_tree, BatchBlameAnswer, BatchBlameCase, FailureCauseTag, FailureClass,
    LogEvidenceConfig,
};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/batch-blame-cases/cases")
}

fn load_case(case_dir: &Path) -> BatchBlameCase {
    let case_json = fs::read_to_string(case_dir.join("case.json")).expect("case.json");
    let mut case: BatchBlameCase = serde_json::from_str(&case_json).expect("parse case");
    case.base_fixture_files = base_fixture_files(case_dir);
    case
}

fn discover_cases() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(fixtures_root()).expect("cases dir") {
        let entry = entry.expect("dir entry");
        if entry.path().join("case.json").is_file() {
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

fn failure_class_from_answer_cause(cause: &str) -> FailureClass {
    match cause {
        "develop_red" => FailureClass::Base,
        "flake" => FailureClass::Flake,
        _ => FailureClass::Real,
    }
}

#[test]
fn failure_classifier_matches_twelve_case_keys() {
    for case_dir in discover_cases() {
        let case = load_case(&case_dir);
        let answer_json = fs::read_to_string(case_dir.join("answer.json")).expect("answer.json");
        let answer: BatchBlameAnswer = serde_json::from_str(&answer_json).expect("parse answer");

        let retry_passed = answer.retry.then_some(true);

        for expect in &answer.failures {
            let got = case
                .observed
                .failure_class_for(&expect.failed, retry_passed);
            let want = failure_class_from_answer_cause(&expect.cause);
            assert_eq!(
                got, want,
                "case {} failure {} cause {}",
                case.id, expect.failed, expect.cause
            );
        }
        if answer
            .failures
            .iter()
            .all(|f| failure_class_from_answer_cause(&f.cause).rejects_nobody())
        {
            assert!(
                answer.reject.is_empty(),
                "case {}: all signals reject nobody but reject={:?}",
                case.id,
                answer.reject
            );
        }
    }
}

#[test]
fn import_blame_skews_first_probe_toward_rejected_pr() {
    let config = LogEvidenceConfig::default();
    let attr = AttributionConfig::default();
    for case_dir in discover_cases() {
        let case = load_case(&case_dir);
        let answer_json = fs::read_to_string(case_dir.join("answer.json")).expect("answer.json");
        let answer: BatchBlameAnswer = serde_json::from_str(&answer_json).expect("parse answer");
        if answer.reject.is_empty() {
            continue;
        }

        let tmp = tempdir().expect("tempdir");
        materialize_batch_tree(&case_dir, &case, tmp.path()).expect("materialize");
        let blamed = blame_by_imports(tmp.path(), &case).expect("blame");
        let implicated: Vec<u64> = blamed
            .first()
            .map(|b| b.implicated_prs.clone())
            .unwrap_or_default();

        let belief = belief_from_import_implication(&case.arming_order, &implicated, &config);
        let reject_implicated: Vec<u64> = answer
            .reject
            .iter()
            .copied()
            .filter(|r| implicated.contains(r))
            .collect();
        if reject_implicated.is_empty() {
            continue;
        }
        let probe = first_probe_prs(&belief, "batch failed", &attr);
        assert!(
            probe.iter().any(|p| reject_implicated.contains(p)),
            "case {} probe {:?} should touch import-visible reject {:?}",
            case.id,
            probe,
            reject_implicated
        );
    }
}

#[test]
fn twelve_case_decision_from_blame_and_observed_evidence() {
    for case_dir in discover_cases() {
        let case = load_case(&case_dir);
        let answer_json = fs::read_to_string(case_dir.join("answer.json")).expect("answer.json");
        let answer: BatchBlameAnswer = serde_json::from_str(&answer_json).expect("parse answer");

        let tmp = tempdir().expect("tempdir");
        materialize_batch_tree(&case_dir, &case, tmp.path()).expect("materialize");
        let blamed = blame_by_imports(tmp.path(), &case).expect("blame");
        let analyses = analyze_batch_from_blame(&case, &blamed);
        let replay_analyses = analyses_from_blame(&case, &blamed);

        assert_eq!(
            analyses.len(),
            answer.failures.len(),
            "case {} analysis count",
            case.id
        );
        for expect in &answer.failures {
            let idx = case
                .observed
                .batch_failed
                .iter()
                .position(|f| f == &expect.failed)
                .unwrap_or_else(|| {
                    panic!("case {} batch_failed missing {}", case.id, expect.failed)
                });
            let inferred = &analyses[idx];
            assert_eq!(
                inferred.culprit_sets, expect.culprit_sets,
                "case {} failure {} culprit_sets",
                case.id, expect.failed
            );
            assert_eq!(
                FailureCauseTag::parse(&expect.cause),
                inferred.cause,
                "case {} failure {} cause tag",
                case.id,
                expect.failed
            );
        }

        let got = decide_with_replay_rules(&case, &replay_analyses, &blamed);
        let mut want_reject = answer.reject.clone();
        want_reject.sort();
        let mut got_reject = got.reject.clone();
        got_reject.sort();
        assert_eq!(got_reject, want_reject, "case {} reject", case.id);
        let mut want_land = answer.land.clone();
        want_land.sort();
        let mut got_land = got.land.clone();
        got_land.sort();
        assert_eq!(got_land, want_land, "case {} land", case.id);
        assert_eq!(got.retry, answer.retry, "case {} retry", case.id);
    }
}

#[test]
fn import_blame_matches_answer_key() {
    for case_dir in discover_cases() {
        let case = load_case(&case_dir);
        let answer_json = fs::read_to_string(case_dir.join("answer.json")).expect("answer.json");
        let answer: BatchBlameAnswer = serde_json::from_str(&answer_json).expect("parse answer");

        let tmp = tempdir().expect("tempdir");
        materialize_batch_tree(&case_dir, &case, tmp.path()).expect("materialize");

        let blamed = blame_by_imports(tmp.path(), &case).expect("blame");

        assert_eq!(blamed.len(), answer.failures.len(), "case {}", case.id);

        for expect in &answer.failures {
            let got = blamed
                .iter()
                .find(|b| b.failure == expect.failed)
                .unwrap_or_else(|| panic!("case {} missing failure {}", case.id, expect.failed));
            let mut got_prs = got.implicated_prs.clone();
            got_prs.sort();
            let mut expected: std::collections::BTreeSet<u64> =
                expect.implicated_by_imports.iter().copied().collect();
            for inv in &expect.invisible_to_imports {
                if !inv.why.contains("no file dependency") {
                    expected.insert(inv.pr);
                }
            }
            let mut expected: Vec<u64> = expected.into_iter().collect();
            expected.sort();
            assert_eq!(
                got_prs, expected,
                "case {} failure {} (import + invisible suspects)",
                case.id, got.failure
            );
            if let Some(breaker) = answer.reject.first() {
                assert!(
                    blamed.iter().any(|r| r.implicated_prs.contains(breaker)),
                    "case {} true breaker {} must stay a suspect on some failure",
                    case.id,
                    breaker
                );
            }
        }
    }
}
