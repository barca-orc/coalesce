//! Turn Depot CI job rows + logs into blame inputs (shadow-run #6).

use crate::depot::JobStatus;
use coalesce_parser::{digest_ci_log, failure_reference_id};

#[derive(Clone, Debug, Default)]
pub struct ObservedCiFailure {
    pub batch_failed: Vec<String>,
    pub failed_jobs: Vec<String>,
    /// Filled from host tip suite observation, not job-name heuristics.
    pub develop_failed: Vec<String>,
    /// `false` when a same-tree CI redispatch passed (flake).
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

/// Failing tests named by the log's summary lines. Traceback frames are locations, never
/// failing tests.
fn failures_from_log(log_text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in digest_ci_log(log_text)
        .primary_failures
        .iter()
        .map(failure_reference_id)
    {
        if !id.is_empty() && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Mark observation after a same-ref CI redispatch passed (checklist B8).
pub fn observed_with_retry_pass(mut observed: ObservedCiFailure) -> ObservedCiFailure {
    observed.deterministic = Some(false);
    observed
}

/// Parse batch failures from a Depot run's jobs + log. Does not infer tip-red or flakes from log text.
pub fn observed_from_depot_jobs(jobs: &[JobStatus], log_text: &str) -> ObservedCiFailure {
    let cleaned = coalesce_parser::strip_ansi(log_text);
    let log_text = cleaned.as_ref();
    let mut failed_job_names: Vec<String> = Vec::new();
    for job in jobs {
        let status = job.status.to_lowercase();
        if status == "failed" || status == "failure" {
            let label = job_label(job);
            if !label.is_empty() {
                failed_job_names.push(label);
            }
        }
    }

    let mut batch_failed = failures_from_log(log_text);
    if batch_failed.is_empty() {
        batch_failed.clone_from(&failed_job_names);
    }

    ObservedCiFailure {
        batch_failed,
        failed_jobs: failed_job_names,
        develop_failed: Vec::new(),
        deterministic: Some(true),
        log_excerpt: log_text.chars().take(32_768).collect(),
    }
}
