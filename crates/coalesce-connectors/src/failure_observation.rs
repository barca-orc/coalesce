//! Turn Depot CI job rows + logs into blame inputs (shadow-run #6).

use crate::depot::JobStatus;
use coalesce_parser::{digest_ci_log, failure_reference_id};

#[derive(Clone, Debug, Default)]
pub struct ObservedCiFailure {
    pub batch_failed: Vec<String>,
    pub develop_failed: Vec<String>,
    /// `false` when a retry companion job passed or logs mark flake.
    pub deterministic: Option<bool>,
    pub log_excerpt: String,
}

fn job_label(job: &JobStatus) -> String {
    if !job.job_display_name.is_empty() {
        job.job_display_name.clone()
    } else {
        job.job_key.clone()
    }
}

fn job_is_base_check(job: &JobStatus) -> bool {
    let s = format!("{} {}", job.job_key, job.job_display_name).to_lowercase();
    [
        "develop",
        "main-branch",
        "base-branch",
        "target-branch",
        "tip-red",
        "develop_red",
        "on-main",
        "branch-base",
    ]
    .iter()
    .any(|needle| s.contains(needle))
}

fn job_is_retry(job: &JobStatus) -> bool {
    let s = job_label(job).to_lowercase();
    s.contains("retry") || s.contains("re-run") || s.contains("rerun")
}

fn log_indicates_flake(log_text: &str) -> bool {
    let lower = log_text.to_lowercase();
    lower.contains("flaky")
        || lower.contains("passed on retry")
        || lower.contains("retry passed")
        || lower.contains("known flake")
}

fn failures_from_log(log_text: &str) -> Vec<String> {
    let digest = digest_ci_log(log_text);
    let mut out: Vec<String> = digest
        .primary_failures
        .iter()
        .map(failure_reference_id)
        .filter(|s| !s.is_empty())
        .collect();
    if !out.is_empty() {
        return out;
    }
    for loc in &digest.locations {
        if loc.path.extension().is_some_and(|e| e == "py" || e == "ts" || e == "rs") {
            let id = loc.path.to_string_lossy().into_owned();
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Heuristic: log test nodes + base/retry jobs + aggregate log for flake/red-base.
pub fn observed_from_depot_jobs(jobs: &[JobStatus], log_text: &str) -> ObservedCiFailure {
    let mut failed_job_names: Vec<String> = Vec::new();
    let mut any_base_failed = false;
    let mut batch_job_failed = false;
    let mut retry_passed = false;
    let mut batch_job_passed = false;

    for job in jobs {
        let label = job_label(job);
        let status = job.status.to_lowercase();
        let failed = status == "failed" || status == "failure";
        let passed = status == "success" || status == "passed" || status == "finished";
        if failed {
            if job_is_base_check(job) {
                any_base_failed = true;
            } else if job_is_retry(job) {
                // retry job itself failed — not a flake clear
            } else {
                batch_job_failed = true;
                if !label.is_empty() {
                    failed_job_names.push(label);
                }
            }
        } else if passed {
            if job_is_retry(job) {
                retry_passed = true;
            }
            if !job_is_base_check(job) && !job_is_retry(job) {
                batch_job_passed = true;
            }
        }
    }

    let mut batch_failed = failures_from_log(log_text);
    if batch_failed.is_empty() {
        batch_failed = failed_job_names.clone();
    }

    let develop_failed = if any_base_failed {
        if batch_failed.is_empty() {
            failed_job_names.clone()
        } else {
            batch_failed.clone()
        }
    } else {
        Vec::new()
    };

    let flake = log_indicates_flake(log_text)
        || retry_passed && (batch_job_failed || !batch_failed.is_empty());
    let deterministic = if flake {
        Some(false)
    } else if any_base_failed && batch_job_passed {
        Some(true)
    } else {
        Some(true)
    };

    ObservedCiFailure {
        batch_failed,
        develop_failed,
        deterministic,
        log_excerpt: log_text.chars().take(32_768).collect(),
    }
}