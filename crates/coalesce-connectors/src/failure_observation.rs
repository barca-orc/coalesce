//! Turn Depot CI job rows + logs into blame inputs (shadow-run #6); extend toward full `BatchBlameCase`.

use crate::depot::JobStatus;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub struct ObservedCiFailure {
    pub batch_failed: Vec<String>,
    pub log_excerpt: String,
}

/// Heuristic: failed job keys / display names become synthetic failure ids; logs appended for attribution.
pub fn observed_from_depot_jobs(jobs: &[JobStatus], log_text: &str) -> ObservedCiFailure {
    let mut failed: BTreeSet<String> = BTreeSet::new();
    for job in jobs {
        if job.status == "failed" {
            let name = if job.job_display_name.is_empty() {
                job.job_key.clone()
            } else {
                job.job_display_name.clone()
            };
            if !name.is_empty() {
                failed.insert(name);
            }
        }
    }
    ObservedCiFailure {
        batch_failed: failed.into_iter().collect(),
        log_excerpt: log_text.chars().take(32_768).collect(),
    }
}