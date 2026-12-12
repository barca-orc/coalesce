//! Build [`BatchBlameCase`] from engine snapshot + host observations (shadow-run #6).

use crate::failure_attribution::{self, FailureAttributionError};
use coalesce_blame::BatchBlameCase;
use coalesce_connectors::ObservedCiFailure;
use coalesce_effects::{EffectsError, PullRequestPort};
use coalesce_engine::{BatchId, EngineSnapshot};
use std::path::Path;

fn map_attr_err(e: FailureAttributionError) -> EffectsError {
    match e {
        FailureAttributionError::Effects(e) => e,
        FailureAttributionError::Parse(e) => EffectsError::Ci(e.to_string()),
    }
}

pub async fn blame_case_for_batch<P: PullRequestPort + ?Sized>(
    pr_port: &P,
    snapshot: &EngineSnapshot,
    batch: BatchId,
    observed: &ObservedCiFailure,
    tip_failed_tests: &[String],
    workspace: Option<&Path>,
) -> Result<BatchBlameCase, EffectsError> {
    failure_attribution::build_blame_case_for_batch(
        pr_port,
        snapshot,
        batch,
        observed,
        tip_failed_tests,
        workspace,
    )
        .await
        .map_err(map_attr_err)
}