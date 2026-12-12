//! Live failure → blame decision from Depot run + GitHub PR diffs (shadow dry-run #3).

use crate::failure_case::blame_case_for_batch;
use crate::failure_pipeline::{run_failure_pipeline_on_case, FailurePipelineError, FailurePipelineResult};
use coalesce_connectors::{observed_from_depot_jobs, DepotConnector, GitHubConnector};
use coalesce_effects::{CiLogPort, CiRunId};
use coalesce_engine::{BatchId, Engine};
use std::path::Path;

pub async fn failure_pipeline_from_depot_run(
    github: &GitHubConnector,
    depot: &DepotConnector,
    engine: &Engine,
    batch: BatchId,
    depot_run_id: &str,
    tip_failed_tests: &[String],
    workspace: &Path,
) -> Result<FailurePipelineResult, FailurePipelineError> {
    use coalesce_connectors::depot::ci_run_id;
    use coalesce_effects::EffectsError;

    let run = CiRunId(ci_run_id(depot_run_id));
    let jobs = depot
        .per_job_results(&run)
        .await
        .map_err(|e: EffectsError| {
            FailurePipelineError::Io(std::io::Error::new(
                std::io::ErrorKind::Other,
                e.to_string(),
            ))
        })?;
    let log_text = depot
        .fetch_run_log(&run)
        .await
        .map(|l| l.text)
        .unwrap_or_default();
    let observed = observed_from_depot_jobs(&jobs, &log_text);
    let case = blame_case_for_batch(
        github,
        engine.snapshot(),
        batch,
        &observed,
        tip_failed_tests,
        Some(workspace),
    )
    .await
        .map_err(|e| {
            FailurePipelineError::Io(std::io::Error::new(
                std::io::ErrorKind::Other,
                e.to_string(),
            ))
        })?;
    run_failure_pipeline_on_case(workspace, case)
}