//! [Depot](https://depot.dev) remote CI via **`pr-checks.yml`** workflow dispatch (GitHub Actions API).

mod client;
mod config;

pub use client::{JobRow, RunSnapshot};
pub use config::DepotConfig;

use async_trait::async_trait;
use client::{ci_run_id, parse_ci_run_id, DepotWorkflowClient};
use coalesce_effects::{
    BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, RawCiLog,
};
use coalesce_engine::{BatchId, Revision};
use std::sync::Arc;

#[derive(Clone)]
pub struct DepotConnector {
    client: Arc<DepotWorkflowClient>,
    last_ref: Arc<tokio::sync::Mutex<Option<String>>>,
}

impl DepotConnector {
    pub fn new(config: DepotConfig) -> Result<Self, EffectsError> {
        Ok(Self {
            client: Arc::new(DepotWorkflowClient::new(config)?),
            last_ref: Arc::new(tokio::sync::Mutex::new(None)),
        })
    }

    pub async fn cancel_run(&self, run: &CiRunId) -> Result<(), EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        self.client.cancel_run(id).await
    }

    pub async fn per_job_results(&self, run: &CiRunId) -> Result<Vec<JobRow>, EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        self.client.job_results(id).await
    }
}

fn map_run_to_status(snap: RunSnapshot) -> Result<Option<CiStatus>, EffectsError> {
    if snap.status != "completed" {
        return Ok(None);
    }
    let conclusion = snap.conclusion.unwrap_or_default();
    let status = match conclusion.as_str() {
        "success" => CiStatus::Passed,
        "cancelled" => CiStatus::Cancelled {
            reason: "workflow cancelled".into(),
        },
        "timed_out" => CiStatus::Transient {
            reason: "workflow timed out".into(),
        },
        _ => CiStatus::Failed {
            reason: format!("workflow conclusion: {conclusion}"),
        },
    };
    Ok(Some(status))
}

#[async_trait]
impl CiPort for DepotConnector {
    async fn trigger_batch(
        &self,
        batch: BatchId,
        revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        let git_ref = revision.0.clone();
        self.client
            .dispatch_pr_checks(&git_ref, batch.0)
            .await?;
        *self.last_ref.lock().await = Some(git_ref.clone());
        let run_id = self.client.find_latest_run_id_for_ref(&git_ref).await?;
        Ok(CiRunId(ci_run_id(run_id)))
    }

    fn poll_until_complete(&self, run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        let client = Arc::clone(&self.client);
        let run_key = run.0.clone();
        Box::pin(async move {
            let id = parse_ci_run_id(&run_key).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
            for _ in 0..120 {
                let snap = client.run_status(id).await?;
                if let Some(done) = map_run_to_status(snap)? {
                    return Ok(done);
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(EffectsError::Ci("workflow poll timeout".into()))
        })
    }
}

#[async_trait]
impl CiLogPort for DepotConnector {
    async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        let text = self.client.download_run_log(id).await?;
        Ok(RawCiLog::from_str(text))
    }

    async fn fetch_batch_log(&self, _batch: BatchId) -> Result<RawCiLog, EffectsError> {
        Err(EffectsError::Ci(
            "fetch_batch_log: use CiRunId from trigger_batch for Depot".into(),
        ))
    }
}