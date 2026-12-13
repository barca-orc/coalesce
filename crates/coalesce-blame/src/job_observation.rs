//! Derive `develop_failed` and flake signals from per-job batch vs tip attempts.

use crate::case::ObservedFailures;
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

fn tip_unknown(status: &str) -> bool {
    !status.is_empty() && !is_failed(status) && !is_passed(status)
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
        if !is_failed(&job.batch) || job.name.is_empty() {
            continue;
        }
        if is_passed(&job.tip) {
            failures.push(canonical_batch_failure_id(&job.name, batch_failed));
        } else if tip_unknown(&job.tip) {
            failures.push(canonical_batch_failure_id(&job.name, batch_failed));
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
    fn solo_uses_batch_failed_param_ids() {
        let file = JobObservationFile {
            jobs: vec![JobSignalRecord {
                name: "tests/test_limits.py::test_low_is_below_high".into(),
                batch: "failed".into(),
                tip: "passed".into(),
            }],
            tip_failed_tests: vec![],
        };
        let batch = vec!["tests/test_limits.py::test_low_is_below_high[brackish]".into()];
        let solo = solo_from_job_records(&file, &[71], &batch);
        let fs = solo.get(&71).expect("solo");
        assert_eq!(fs, &batch);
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
