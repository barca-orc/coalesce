//! Derive `develop_failed` and flake signals from per-job batch vs tip attempts.

use crate::case::ObservedFailures;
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
            && !develop.contains(&job.name)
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
    for (pr, fs) in solo_from_job_records(file, arming_order) {
        observed.solo_on_tip_failed.insert(pr, fs);
    }
}

pub fn solo_from_job_records(
    file: &JobObservationFile,
    arming_order: &[u64],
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
        if is_failed(&job.batch) && is_passed(&job.tip) && !job.name.is_empty() {
            failures.push(job.name.clone());
        }
    }
    failures.retain(|f| !tip_red.contains(f));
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
        let solo = solo_from_job_records(&file, &[101]);
        assert!(solo.is_empty());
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
