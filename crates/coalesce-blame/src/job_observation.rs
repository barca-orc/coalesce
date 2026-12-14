//! Derive `develop_failed` and flake signals from per-job batch vs tip attempts.

use crate::case::{ObservedFailures, TargetResult};
use crate::test_id::pytest_node_ids_match;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct JobSignalRecord {
    pub name: String,
    /// `passed` | `failed` | `skipped` | empty = unknown
    #[serde(default)]
    pub batch: String,
    #[serde(default)]
    pub tip: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct JobObservationFile {
    #[serde(default)]
    pub jobs: Vec<JobSignalRecord>,
    /// Explicit tip-only test failures (same as legacy `tip_failed_tests`).
    #[serde(default)]
    pub tip_failed_tests: Vec<String>,
}

fn is_failed(status: &str) -> bool {
    matches!(
        status.to_lowercase().as_str(),
        "failed" | "failure" | "error"
    )
}

fn is_passed(status: &str) -> bool {
    matches!(status.to_lowercase().as_str(), "passed" | "success")
}

/// Merge `observed_jobs.json` / `tip_jobs.json` into fixture observations.
pub fn merge_job_observations(observed: &mut ObservedFailures, file: &JobObservationFile) {
    let mut develop = observed.develop_failed.clone();
    for job in &file.jobs {
        if is_failed(&job.batch)
            && is_failed(&job.tip)
            && !job.name.is_empty()
            && !develop.iter().any(|d| pytest_node_ids_match(d, &job.name))
        {
            develop.push(job.name.clone());
        }
    }
    for t in &file.tip_failed_tests {
        if !develop.contains(t) {
            develop.push(t.clone());
        }
    }
    observed.develop_failed = develop;
    for failed in observed.batch_failed.clone() {
        let tip_passed = file
            .jobs
            .iter()
            .any(|j| pytest_node_ids_match(&j.name, &failed) && is_passed(&j.tip));
        if tip_passed && !observed.target_passed.contains(&failed) {
            observed.target_passed.push(failed);
        }
    }
    if observed.target == TargetResult::Unknown {
        observed.target = target_from_job_records(file, &observed.batch_failed);
    }
}

/// Known only when every batch failure has a tip job that explicitly passed or failed.
fn target_from_job_records(file: &JobObservationFile, batch_failed: &[String]) -> TargetResult {
    if !file.tip_failed_tests.is_empty() {
        return TargetResult::Failed;
    }
    let tip_for = |failed: &String| {
        file.jobs
            .iter()
            .find(|j| pytest_node_ids_match(&j.name, failed))
            .map(|j| j.tip.as_str())
    };
    let tips: Vec<Option<&str>> = batch_failed.iter().map(tip_for).collect();
    if tips.is_empty()
        || tips
            .iter()
            .any(|t| !t.is_some_and(|s| is_failed(s) || is_passed(s)))
    {
        return TargetResult::Unknown;
    }
    if tips.iter().any(|t| t.is_some_and(is_failed)) {
        TargetResult::Failed
    } else {
        TargetResult::Passed
    }
}

pub fn merge_solo_from_job_records(
    observed: &mut ObservedFailures,
    file: &JobObservationFile,
    arming_order: &[u64],
) {
    for (pr, fs) in solo_from_job_records(file, arming_order, &observed.batch_failed) {
        observed.solo_on_tip_failed.insert(pr, fs);
    }
}

fn canonical_batch_failure_id(job_name: &str, batch_failed: &[String]) -> String {
    batch_failed
        .iter()
        .find(|b| pytest_node_ids_match(b, job_name))
        .cloned()
        .unwrap_or_else(|| job_name.to_string())
}

pub fn solo_from_job_records(
    file: &JobObservationFile,
    arming_order: &[u64],
    batch_failed: &[String],
) -> std::collections::HashMap<u64, Vec<String>> {
    use std::collections::HashMap;
    let mut solo = HashMap::new();
    if arming_order.len() != 1 {
        return solo;
    }
    let pr = arming_order[0];
    let mut failures = Vec::new();
    let tip_red: std::collections::BTreeSet<String> = file
        .tip_failed_tests
        .iter()
        .cloned()
        .chain(
            file.jobs
                .iter()
                .filter(|j| is_failed(&j.tip))
                .map(|j| j.name.clone())
                .filter(|n| !n.is_empty()),
        )
        .collect();
    for job in &file.jobs {
        if job.name.is_empty() {
            continue;
        }
        let canon = canonical_batch_failure_id(&job.name, batch_failed);
        if !batch_failed
            .iter()
            .any(|f| pytest_node_ids_match(f, &canon))
        {
            continue;
        }
        if is_passed(&job.tip) {
            failures.push(canon);
        }
    }
    failures.retain(|f| !tip_red.iter().any(|t| pytest_node_ids_match(t, f)));
    failures.sort();
    failures.dedup();
    if !failures.is_empty() {
        solo.insert(pr, failures);
    }
    solo
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target_for(tip: &str) -> TargetResult {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/a.py::test_x".into(),
                batch: "failed".into(),
                tip: tip.into(),
            }],
            tip_failed_tests: vec![],
        };
        let mut observed = ObservedFailures {
            batch_failed: vec!["tests/a.py::test_x[p]".into()],
            ..Default::default()
        };
        merge_job_observations(&mut observed, &file);
        observed.target
    }

    #[test]
    fn target_known_only_from_explicit_tip_results() {
        assert_eq!(target_for("passed"), TargetResult::Passed);
        assert_eq!(target_for("failed"), TargetResult::Failed);
        assert_eq!(target_for("skipped"), TargetResult::Unknown);
        assert_eq!(target_for(""), TargetResult::Unknown);
    }

    #[test]
    fn tip_passed_lists_batch_only_failure() {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/test_probe.py::test_probe_salt".into(),
                batch: "failed".into(),
                tip: "passed".into(),
            }],
            tip_failed_tests: vec![],
        };
        let batch = vec!["tests/test_probe.py::test_probe_salt".into()];
        let solo = solo_from_job_records(&file, &[31], &batch);
        assert_eq!(
            solo.get(&31).map(|v| v.as_slice()),
            Some([("tests/test_probe.py::test_probe_salt".to_string())].as_slice())
        );
    }

    #[test]
    fn tip_failed_same_test_is_develop_red_not_solo() {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/test_a.py::test_a".into(),
                batch: "failed".into(),
                tip: "failed".into(),
            }],
            tip_failed_tests: vec![],
        };
        let solo = solo_from_job_records(&file, &[101], &[]);
        assert!(solo.is_empty());
    }

    #[test]
    fn unknown_tip_does_not_count_as_passed_on_tip() {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/test_a.py::test_a".into(),
                batch: "failed".into(),
                tip: String::new(),
            }],
            tip_failed_tests: vec![],
        };
        let solo = solo_from_job_records(&file, &[101], &[]);
        assert!(solo.is_empty());
    }

    #[test]
    fn canonical_batch_failure_id_matches_param_batch_failed() {
        let batch = vec!["tests/test_limits.py::test_low_is_below_high[brackish]".into()];
        assert_eq!(
            canonical_batch_failure_id("tests/test_limits.py::test_low_is_below_high", &batch),
            batch[0]
        );
    }

    #[test]
    fn both_failed_becomes_develop_red() {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/test_a.py::test_a".into(),
                batch: "failed".into(),
                tip: "failed".into(),
            }],
            tip_failed_tests: vec![],
        };
        let mut obs = ObservedFailures {
            batch_failed: vec!["tests/test_a.py::test_a".into()],
            ..ObservedFailures::default()
        };
        merge_job_observations(&mut obs, &file);
        assert!(obs
            .develop_failed
            .contains(&"tests/test_a.py::test_a".into()));
    }
}
