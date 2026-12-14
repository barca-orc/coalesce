//! Fetch host reconcile view from connectors and persist under the state dir.

use crate::state_store::StateStore;
use coalesce_connectors::{
    host_reconcile_view_from_github, host_reconcile_view_with_depot,
    host_reconcile_view_with_github_actions, DepotConfig, DepotConnector, GitHubConfig,
    GitHubConnector,
};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HostSyncError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("connector: {0}")]
    Connector(String),
}

pub async fn sync_github_host(
    store: &StateStore,
    github_config: &Path,
) -> Result<(), HostSyncError> {
    sync_host(store, github_config, None, false).await
}

/// Target-tip CI failures from the last `sync-host` (checklist B10).
pub fn tip_failed_tests_from_store(store: &StateStore) -> Vec<String> {
    use crate::state_store::load_host_file;
    let Ok(view) = load_host_file(&store.host_path()) else {
        return Vec::new();
    };
    let confirmed_pass = store.read_journal().is_ok_and(|journal| {
        crate::isolation_evidence::last_target_health(&journal, &view.branch_tip.0) == Some(true)
    });
    if confirmed_pass {
        Vec::new()
    } else {
        view.tip_failed_tests
    }
}

/// GitHub tip + armed PRs; when `depot_config` is set, merge Depot suite state for in-flight batches.
pub async fn sync_host(
    store: &StateStore,
    github_config: &Path,
    depot_config: Option<&Path>,
    shadow_observe: bool,
) -> Result<(), HostSyncError> {
    let text = std::fs::read_to_string(github_config)?;
    let cfg: GitHubConfig = serde_json::from_str(&text)?;
    let github =
        GitHubConnector::new(cfg.clone()).map_err(|e| HostSyncError::Connector(e.to_string()))?;

    let depot = if let Some(path) = depot_config {
        let depot_text = std::fs::read_to_string(path)?;
        let depot_cfg: DepotConfig = serde_json::from_str(&depot_text)?;
        Some(DepotConnector::new(depot_cfg).map_err(|e| HostSyncError::Connector(e.to_string()))?)
    } else {
        None
    };

    let mut snapshot = store
        .load_snapshot()
        .map_err(|e| HostSyncError::Connector(e.to_string()))?;
    if let Some(max) = cfg.max_batch_size.filter(|&n| n > 0) {
        if let Some(snap) = snapshot.as_mut() {
            snap.config.max_batch_size = max;
            store
                .save_snapshot(snap)
                .map_err(|e| HostSyncError::Connector(e.to_string()))?;
        }
    }
    let journal = store
        .read_journal()
        .map_err(|e| HostSyncError::Connector(e.to_string()))?;
    let ci_details: Vec<serde_json::Value> = journal
        .iter()
        .filter(|l| l.kind == "ci_run_started")
        .map(|l| l.detail.clone())
        .collect();
    let shadow_scored: Vec<serde_json::Value> = journal
        .iter()
        .filter(|l| l.kind == "shadow_depot_run_scored")
        .map(|l| l.detail.clone())
        .collect();

    let view = if let Some(depot) = depot.as_ref() {
        let batch_prefix = if shadow_observe {
            cfg.observe_batch_ref_prefix
                .as_deref()
                .unwrap_or(cfg.batch_ref_prefix.as_str())
        } else {
            cfg.batch_ref_prefix.as_str()
        };
        let ref_mode = if shadow_observe {
            cfg.observe_batch_ref_mode
        } else {
            coalesce_connectors::ObserveBatchRefMode::ExactBatchId
        };
        host_reconcile_view_with_depot(
            &github,
            &cfg,
            snapshot.as_ref(),
            &ci_details,
            &shadow_scored,
            depot,
            batch_prefix,
            ref_mode,
        )
        .await
    } else if cfg.ci_workflow.is_some() {
        host_reconcile_view_with_github_actions(&github, &cfg, snapshot.as_ref(), &ci_details).await
    } else {
        host_reconcile_view_from_github(&github).await
    }
    .map_err(|e| HostSyncError::Connector(e.to_string()))?;

    let mut view = view;
    if let Some(snap) = snapshot.as_ref() {
        view.merged_pull_requests = github
            .merged_pull_requests_for_snapshot(snap)
            .await
            .map_err(|e| HostSyncError::Connector(e.to_string()))?;
    }

    store
        .ensure_dir()
        .map_err(|e| HostSyncError::Connector(e.to_string()))?;
    let out = serde_json::to_string_pretty(&view)?;
    std::fs::write(store.host_path(), out)?;
    Ok(())
}
