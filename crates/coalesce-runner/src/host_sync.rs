//! Fetch host reconcile view from connectors and persist under the state dir.

use crate::state_store::StateStore;
use coalesce_connectors::{host_reconcile_view_from_github, GitHubConfig, GitHubConnector};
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

pub async fn sync_github_host(store: &StateStore, github_config: &Path) -> Result<(), HostSyncError> {
    let text = std::fs::read_to_string(github_config)?;
    let cfg: GitHubConfig = serde_json::from_str(&text)?;
    let github = GitHubConnector::new(cfg).map_err(|e| HostSyncError::Connector(e.to_string()))?;
    let view = host_reconcile_view_from_github(&github)
        .await
        .map_err(|e| HostSyncError::Connector(e.to_string()))?;
    store.ensure_dir().map_err(|e| HostSyncError::Connector(e.to_string()))?;
    let out = serde_json::to_string_pretty(&view)?;
    std::fs::write(store.host_path(), out)?;
    Ok(())
}