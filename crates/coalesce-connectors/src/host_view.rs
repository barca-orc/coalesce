//! Build [`HostReconcileView`] from live connector reads (shadow-run #4 wiring).

use crate::depot::{map_terminal_run_status, parse_ci_run_id, DepotConnector, RunStatusResponse};
use crate::github::GitHubConnector;
use coalesce_effects::EffectsError;
use coalesce_engine::BatchStatus;
use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
use coalesce_engine::{EngineSnapshot, PullRequestId};
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CiRunJournalHint {
    pub batch: u32,
    pub run: String,
}

/// Tip + armed queue from GitHub; batch runs from snapshot + Depot poll when configured.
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

pub fn ci_run_hints_from_journal_lines(
    lines: &[serde_json::Value],
) -> Vec<CiRunJournalHint> {
    let mut by_batch: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for detail in lines {
        if detail.get("batch").is_none() || detail.get("run").is_none() {
            continue;
        }
        let batch = detail["batch"].as_u64().unwrap_or(0) as u32;
        let run = detail["run"].as_str().unwrap_or_default().to_string();
        by_batch.insert(batch, run);
    }
    by_batch
        .into_iter()
        .map(|(batch, run)| CiRunJournalHint { batch, run })
        .collect()
}

fn host_suite_from_depot_run(resp: &RunStatusResponse) -> HostSuiteState {
    if map_terminal_run_status(resp).is_none() {
        return HostSuiteState::Pending;
    }
    if resp
        .workflows
        .iter()
        .flat_map(|w| w.jobs.iter())
        .any(|j| j.status == "failed")
        || resp.status == "failed"
    {
        return HostSuiteState::Failed {
            reason: "depot ci failed".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
        };
    }
    if resp.status == "cancelled" {
        return HostSuiteState::Failed {
            reason: "depot ci cancelled".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
        };
    }
    HostSuiteState::Passed
}

/// Add `batch_runs` for in-flight batches using journal run ids and Depot status.
pub async fn depot_batch_runs_for_snapshot(
    snapshot: &EngineSnapshot,
    ci_runs: &[CiRunJournalHint],
    depot: &DepotConnector,
) -> Result<Vec<HostBatchRun>, EffectsError> {
    let mut runs = Vec::new();
    for batch_row in &snapshot.batches {
        let testing = matches!(batch_row.status, BatchStatus::Testing { .. });
        let forming = matches!(batch_row.status, BatchStatus::Forming);
        if !testing && !forming {
            continue;
        }
        let revision = match &batch_row.status {
            BatchStatus::Testing { revision } => Some(revision.clone()),
            _ => None,
        };
        let pull_requests: Vec<PullRequestId> =
            batch_row.pull_requests.iter().copied().collect();
        let hint = ci_runs.iter().find(|h| h.batch == batch_row.id.0);
        let suite = if let Some(hint) = hint {
            if let Some(run_id) = parse_ci_run_id(&hint.run) {
                let status = depot
                    .client_run_status(run_id)
                    .await
                    .unwrap_or_else(|_| RunStatusResponse {
                        status: "running".into(),
                        workflows: vec![],
                    });
                host_suite_from_depot_run(&status)
            } else {
                HostSuiteState::Pending
            }
        } else {
            HostSuiteState::Pending
        };
        runs.push(HostBatchRun {
            batch: batch_row.id,
            pull_requests,
            revision,
            suite,
        });
    }
    Ok(runs)
}

pub async fn host_reconcile_view_with_depot(
    github: &GitHubConnector,
    snapshot: Option<&EngineSnapshot>,
    journal_ci_started_details: &[serde_json::Value],
    depot: Option<&DepotConnector>,
) -> Result<HostReconcileView, EffectsError> {
    let mut view = host_reconcile_view_from_github(github).await?;
    if let (Some(snap), Some(depot)) = (snapshot, depot) {
        let hints = ci_run_hints_from_journal_lines(journal_ci_started_details);
        view.batch_runs = depot_batch_runs_for_snapshot(snap, &hints, depot).await?;
    }
    Ok(view)
}