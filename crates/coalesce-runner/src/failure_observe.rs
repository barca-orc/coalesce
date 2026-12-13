//! Live failure → blame decision from Depot run + GitHub PR diffs (shadow dry-run #3).

use crate::failure_case::blame_case_for_batch;
use crate::failure_pipeline::{
    run_failure_pipeline_on_case, FailurePipelineError, FailurePipelineResult,
};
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
            FailurePipelineError::Io(std::io::Error::other(e.to_string()))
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
    .map_err(|e| FailurePipelineError::Io(std::io::Error::other(e.to_string())))?;
    run_failure_pipeline_on_case(workspace, case)
}

/// Classify + blame + journal `batch_outcome_decision` when a batch fails.
#[allow(clippy::too_many_arguments)]
pub async fn record_failure_decision(
    store: &crate::state_store::StateStore,
    host: &coalesce_engine::reconcile::HostReconcileView,
    github: Option<&GitHubConnector>,
    depot: Option<&DepotConnector>,
    engine: &Engine,
    batch: BatchId,
    reason: &str,
    failure_fixture: Option<&Path>,
    failure_workspace: Option<&Path>,
) -> Result<Option<coalesce_blame::BatchOutcomeDecision>, FailurePipelineError> {
    use crate::failure_pipeline::{
        journal_failure_pipeline, run_failure_pipeline, FailurePipelineResult,
    };
    use coalesce_connectors::ci_run_id_from_host;

    if let Some(fixture) = failure_fixture {
        let pipeline = run_failure_pipeline(fixture)?;
        journal_failure_pipeline(store, batch, &pipeline, reason)
            .map_err(|e| FailurePipelineError::Io(std::io::Error::other(e.to_string())))?;
        return Ok(Some(pipeline.decision));
    }
    let Some(ws) = failure_workspace else {
        return Ok(None);
    };
    let Some(run_key) = ci_run_id_from_host(host, batch) else {
        return Ok(None);
    };
    let Some(depot_id) = run_key.strip_prefix("depot-run-") else {
        return Ok(None);
    };
    let Some(depot) = depot else {
        return Ok(None);
    };
    let Some(github) = github else {
        return Ok(None);
    };
    let pipeline: FailurePipelineResult = failure_pipeline_from_depot_run(
        github,
        depot,
        engine,
        batch,
        depot_id,
        &host.tip_failed_tests,
        ws,
    )
    .await?;
    journal_failure_pipeline(store, batch, &pipeline, reason)
        .map_err(|e| FailurePipelineError::Io(std::io::Error::other(e.to_string())))?;
    let _ = store.append_journal(&crate::state_store::JournalLine {
        kind: "shadow_depot_run_scored".into(),
        detail: serde_json::json!({
            "batch": batch.0,
            "depot_run_id": depot_id,
        }),
    });
    Ok(Some(pipeline.decision))
}
