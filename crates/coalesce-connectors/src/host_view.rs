//! Build [`HostReconcileView`] from live connector reads (shadow-run #4 wiring).

use crate::depot::{
    ci_run_id, map_terminal_run_status, parse_ci_run_id, DepotConnector, ListRunsRow,
    RunStatusResponse,
};
use crate::github::{GitHubConfig, GitHubConnector};
use coalesce_effects::EffectsError;
use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
use coalesce_engine::{BatchId, BatchStatus, EngineSnapshot, PullRequestId, Revision};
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

fn batch_branch_ref(batch_ref_prefix: &str, batch_id: u32) -> String {
    format!("refs/heads/{batch_ref_prefix}{batch_id}")
}

fn pick_run_for_batch<'a>(
    batch_id: u32,
    batch_ref_prefix: &str,
    revision: Option<&Revision>,
    rows: &'a [ListRunsRow],
) -> Option<&'a ListRunsRow> {
    let want_ref = batch_branch_ref(batch_ref_prefix, batch_id);
    let rev = revision.map(|r| r.0.as_str());
    rows.iter()
        .find(|row| row.r#ref == want_ref)
        .or_else(|| {
            rev.and_then(|sha| {
                rows.iter()
                    .find(|row| row.sha == sha || row.sha.starts_with(sha) || sha.starts_with(&row.sha))
            })
        })
        .or_else(|| rows.iter().find(|row| row.r#ref.contains(&format!("{batch_ref_prefix}{batch_id}"))))
}

async fn resolve_depot_run_id(
    batch_id: u32,
    revision: Option<&Revision>,
    batch_ref_prefix: &str,
    depot: &DepotConnector,
    journal_hints: &[CiRunJournalHint],
) -> Result<Option<String>, EffectsError> {
    if let Some(hint) = journal_hints.iter().find(|h| h.batch == batch_id) {
        if let Some(id) = parse_ci_run_id(&hint.run) {
            return Ok(Some(id.to_string()));
        }
    }
    let sha_prefix = revision.map(|r| r.0.as_str());
    let listed = depot.list_runs_for_repo(sha_prefix).await?;
    Ok(pick_run_for_batch(batch_id, batch_ref_prefix, revision, &listed.runs).map(|r| r.run_id.clone()))
}

/// Poll Depot for each in-flight engine batch (batch branch + revision SHA).
pub async fn depot_batch_runs_for_snapshot(
    snapshot: &EngineSnapshot,
    batch_ref_prefix: &str,
    journal_hints: &[CiRunJournalHint],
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
        let depot_run_id =
            resolve_depot_run_id(batch_row.id.0, revision.as_ref(), batch_ref_prefix, depot, journal_hints)
                .await?;
        let suite = if let Some(ref run_id) = depot_run_id {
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
        };
        runs.push(HostBatchRun {
            batch: batch_row.id,
            pull_requests,
            revision,
            suite,
            depot_run_id,
        });
    }
    Ok(runs)
}

pub async fn host_reconcile_view_with_depot(
    github: &GitHubConnector,
    github_cfg: &GitHubConfig,
    snapshot: Option<&EngineSnapshot>,
    journal_ci_started_details: &[serde_json::Value],
    depot: &DepotConnector,
) -> Result<HostReconcileView, EffectsError> {
    let mut view = host_reconcile_view_from_github(github).await?;
    if let Some(snap) = snapshot {
        let hints = ci_run_hints_from_journal_lines(journal_ci_started_details);
        view.batch_runs = depot_batch_runs_for_snapshot(
            snap,
            &github_cfg.batch_ref_prefix,
            &hints,
            depot,
        )
        .await?;
    }
    Ok(view)
}

/// Map [`BatchId`] to the live Depot run id from a synced host view.
pub fn depot_run_id_for_batch(host: &HostReconcileView, batch: BatchId) -> Option<String> {
    host.batch_runs
        .iter()
        .find(|r| r.batch == batch)
        .and_then(|r| r.depot_run_id.clone())
}

/// Normalize to engine [`CiRunId`] storage form (`depot-run-…`).
pub fn ci_run_id_from_depot_host(host: &HostReconcileView, batch: BatchId) -> Option<String> {
    depot_run_id_for_batch(host, batch).map(|id| ci_run_id(&id))
}