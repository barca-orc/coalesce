//! Build [`HostReconcileView`] from live connector reads (shadow-run #4 wiring).

use crate::github::GitHubConnector;
use coalesce_effects::EffectsError;
use coalesce_engine::reconcile::HostReconcileView;

/// Tip + armed queue from GitHub; batch runs still come from engine snapshot / Depot polling (follow-up).
pub async fn host_reconcile_view_from_github(
    github: &GitHubConnector,
) -> Result<HostReconcileView, EffectsError> {
    let branch_tip = github.target_branch_tip().await?;
    let armed = github.list_armed_pull_requests().await?;
    Ok(HostReconcileView {
        branch_tip,
        armed_pull_requests: armed.into_iter().map(|a| a.armed).collect(),
        batch_runs: Vec::new(),
        merged_pull_requests: Vec::new(),
    })
}