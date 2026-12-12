//! Build [`BatchBlameCase`] from engine snapshot + host observations (shadow-run #6).

use coalesce_blame::{BatchBlameCase, ObservedFailures, PullRequestMeta};
use coalesce_connectors::{GitHubConnector, ObservedCiFailure};
use coalesce_effects::{EffectsError, PullRequestPort};
use coalesce_engine::{BatchId, EngineSnapshot};
pub async fn blame_case_for_batch(
    github: &GitHubConnector,
    snapshot: &EngineSnapshot,
    batch: BatchId,
    observed: &ObservedCiFailure,
) -> Result<BatchBlameCase, EffectsError> {
    let batch_row = snapshot
        .batches
        .iter()
        .find(|b| b.id == batch)
        .ok_or_else(|| EffectsError::Ci(format!("unknown batch {}", batch.0)))?;
    let arming_order: Vec<u64> = batch_row.pull_requests.iter().map(|p| p.0).collect();
    let mut prs = Vec::with_capacity(arming_order.len());
    for pr in &batch_row.pull_requests {
        let changed = github.changed_files(*pr).await?;
        prs.push(PullRequestMeta {
            number: pr.0,
            title: String::new(),
            changed_files: changed.paths.clone(),
        });
    }
  Ok(BatchBlameCase {
        id: format!("live-batch-{}", batch.0),
        language: String::new(),
        summary: String::new(),
        arming_order,
        prs,
        observed: ObservedFailures {
            batch_failed: observed.batch_failed.clone(),
            ..ObservedFailures::default()
        },
    })
}