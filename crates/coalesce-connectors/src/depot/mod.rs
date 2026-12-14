//! [Depot CI](https://depot.dev/docs/api/ci/reference) via Connect RPC (`depot ci dispatch`), not GitHub Actions.

mod client;
mod config;

pub use client::{
    ci_run_id, map_terminal_run_status, parse_ci_run_id, JobStatus, ListRunsResponse, ListRunsRow,
    RunStatusResponse,
};
pub use config::DepotConfig;

use async_trait::async_trait;
use client::DepotCiClient;
use coalesce_effects::{BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, RawCiLog};
use coalesce_engine::{BatchId, Revision};
use std::sync::Arc;

#[derive(Clone)]
pub struct DepotConnector {
    client: Arc<DepotCiClient>,
}

impl DepotConnector {
    pub fn new(config: DepotConfig) -> Result<Self, EffectsError> {
        Ok(Self {
            client: Arc::new(DepotCiClient::new(config)?),
        })
    }

    pub async fn cancel_run(&self, run: &CiRunId) -> Result<(), EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        self.client.cancel_run(id).await
    }

    pub async fn client_run_status(&self, run_id: &str) -> Result<RunStatusResponse, EffectsError> {
        self.client.run_status(run_id).await
    }

    pub async fn list_runs_for_repo(
        &self,
        sha_prefix: Option<&str>,
    ) -> Result<ListRunsResponse, EffectsError> {
        const STATUSES: &[&str] = &["queued", "running", "finished", "failed", "cancelled"];
        self.client
            .list_runs(&self.client.config().repo_slug(), sha_prefix, STATUSES)
            .await
    }

    pub async fn trigger_tip_check(&self, revision: Revision) -> Result<CiRunId, EffectsError> {
        let git_ref = revision.0.clone();
        let run_id = self.client.dispatch_workflow(&git_ref, 0).await?;
        Ok(CiRunId(ci_run_id(&run_id)))
    }

    pub fn ordered_ci_workflow(&self) -> Option<&str> {
        self.client
            .config()
            .ordered_ci_workflow
            .as_deref()
            .filter(|workflow| !workflow.trim().is_empty())
    }

    pub fn has_ordered_ci_workflow(&self) -> bool {
        self.ordered_ci_workflow().is_some()
    }

    pub async fn trigger_ordered_tip_check(
        &self,
        revision: Revision,
        order: &str,
    ) -> Result<Option<CiRunId>, EffectsError> {
        let Some(workflow) = self.ordered_ci_workflow() else {
            return Ok(None);
        };
        self.trigger_ordered_workflow(workflow, revision, order)
            .await
            .map(Some)
    }

    pub async fn trigger_ordered_workflow(
        &self,
        workflow: &str,
        revision: Revision,
        order: &str,
    ) -> Result<CiRunId, EffectsError> {
        let id = self
            .client
            .dispatch_workflow_with_inputs(
                &revision.0,
                0,
                workflow,
                Some(("coalesce_test_order", order)),
            )
            .await?;
        Ok(CiRunId(ci_run_id(&id)))
    }

    /// Ordered target runs can prove success only through a receipt in their CI output.
    pub async fn fetch_ordered_target_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        let jobs = self.per_job_results(run).await?;
        let mut logs = Vec::new();
        for job in jobs {
            logs.push(self.client.job_attempt_logs(&job.job_id).await?);
        }
        Ok(RawCiLog::from_text(logs.join("\n")))
    }

    pub async fn scoped_receipt_log(
        &self,
        run: &CiRunId,
        key: &str,
    ) -> Result<String, EffectsError> {
        let jobs = self.per_job_results(run).await?;
        let mut matching = jobs.iter().filter(|job| job.job_key == key);
        let Some(job) = matching.next().filter(|job| job.status == "finished") else {
            return Ok(String::new());
        };
        if matching.next().is_some() {
            return Ok(String::new());
        }
        self.client.job_attempt_logs(&job.job_id).await
    }

    pub async fn trigger_scoped_probe(
        &self,
        batch: BatchId,
        revision: &Revision,
        workflow: &str,
        checks: &str,
    ) -> Result<CiRunId, EffectsError> {
        let run = self
            .client
            .dispatch_workflow_with_inputs(
                &revision.0,
                batch.0,
                workflow,
                Some(("coalesce_checks", checks)),
            )
            .await?;
        Ok(CiRunId(ci_run_id(&run)))
    }

    pub async fn per_job_results(
        &self,
        run: &CiRunId,
    ) -> Result<Vec<client::JobStatus>, EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        let status = self.client.run_status(id).await?;
        Ok(status.workflows.into_iter().flat_map(|w| w.jobs).collect())
    }
}

#[async_trait]
impl CiPort for DepotConnector {
    async fn trigger_batch(
        &self,
        batch: BatchId,
        revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        let git_ref = revision.0.clone();
        let run_id = self.client.dispatch_workflow(&git_ref, batch.0).await?;
        Ok(CiRunId(ci_run_id(&run_id)))
    }

    fn poll_until_complete(&self, run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        let client = Arc::clone(&self.client);
        let run_key = run.0.clone();
        Box::pin(async move {
            let id =
                parse_ci_run_id(&run_key).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
            for _ in 0..240 {
                let snap = client.run_status(id).await?;
                if let Some(terminal) = map_terminal_run_status(&snap) {
                    return Ok(match terminal {
                        Ok(()) => CiStatus::Passed,
                        Err(reason) if reason == "cancelled" => CiStatus::Cancelled { reason },
                        Err(reason) => CiStatus::Failed { reason },
                    });
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            Ok(coalesce_effects::CiStatus::Transient {
                reason: "Depot CI poll timeout".into(),
            })
        })
    }
}

#[async_trait]
impl CiLogPort for DepotConnector {
    async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        let id = parse_ci_run_id(&run.0).ok_or_else(|| EffectsError::Ci("bad run id".into()))?;
        let status = self.client.run_status(id).await?;
        let failed_jobs: Vec<_> = status
            .workflows
            .iter()
            .flat_map(|w| w.jobs.iter())
            .filter(|j| j.status == "failed")
            .collect();
        let text = if failed_jobs.is_empty() {
            String::new()
        } else {
            let mut parts = Vec::new();
            for job in failed_jobs {
                parts.push(self.client.job_attempt_logs(&job.job_id).await?);
            }
            parts.join("\n")
        };
        Ok(RawCiLog::from_text(text))
    }

    async fn fetch_batch_log(&self, _batch: BatchId) -> Result<RawCiLog, EffectsError> {
        Err(EffectsError::Ci(
            "fetch_batch_log: use CiRunId from trigger_batch for Depot".into(),
        ))
    }
}
