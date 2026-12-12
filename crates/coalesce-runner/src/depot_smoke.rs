//! One-shot live Depot API check (checklist A1).

use coalesce_connectors::{DepotConfig, DepotConnector};
use coalesce_effects::{CiLogPort, CiPort};
use coalesce_engine::{BatchId, Revision};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum DepotSmokeError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("effects: {0}")]
    Effects(#[from] coalesce_effects::EffectsError),
}

/// Load config, dispatch `workflow_path` on `git_ref`, poll, print job rows + log head.
pub async fn run_depot_smoke(
    depot_config: &Path,
    git_ref: &str,
    batch_id: u32,
    poll_timeout: Duration,
) -> Result<(), DepotSmokeError> {
    let text = std::fs::read_to_string(depot_config)?;
    let cfg: DepotConfig = serde_json::from_str(&text)?;
    let depot = DepotConnector::new(cfg)?;
    let revision = Revision(git_ref.to_string());
    let run = CiPort::trigger_batch(&depot, BatchId(batch_id), revision).await?;
    eprintln!("dispatched run {}", run.0);

    let deadline = std::time::Instant::now() + poll_timeout;
    let status = loop {
        if std::time::Instant::now() >= deadline {
            return Err(DepotSmokeError::Effects(coalesce_effects::EffectsError::Ci(
                "depot-smoke poll timeout".into(),
            )));
        }
        let id = coalesce_connectors::depot::parse_ci_run_id(&run.0)
            .ok_or_else(|| {
                DepotSmokeError::Effects(coalesce_effects::EffectsError::Ci(
                    "bad run id".into(),
                ))
            })?;
        let snap = depot.client_run_status(id).await?;
        if let Some(terminal) = coalesce_connectors::depot::map_terminal_run_status(&snap) {
            break terminal;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    eprintln!("terminal: {:?}", status);

    let jobs = depot.per_job_results(&run).await?;
    for job in &jobs {
        eprintln!(
            "job {} ({}) status={}",
            job.job_key, job.job_display_name, job.status
        );
    }

    match CiLogPort::fetch_run_log(&depot, &run).await {
        Ok(log) => {
            let head: String = log.text.chars().take(2000).collect();
            eprintln!("--- log (first 2000 chars) ---\n{head}");
        }
        Err(e) => eprintln!("log fetch: {e}"),
    }
    Ok(())
}