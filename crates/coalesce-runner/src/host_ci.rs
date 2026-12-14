//! Which CI backend backs `RunCi` (Depot vs GitHub Actions).

use coalesce_connectors::{DepotConnector, GitHubConnector};
use coalesce_effects::{CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, RawCiLog};
use coalesce_engine::{BatchId, Revision};

pub enum HostCi<'a> {
    Depot(&'a DepotConnector),
    GitHubActions(&'a GitHubConnector),
}

impl<'a> HostCi<'a> {
    pub fn has_ordered_ci_workflow(&self) -> bool {
        match self {
            Self::Depot(depot) => depot.has_ordered_ci_workflow(),
            Self::GitHubActions(github) => github
                .config()
                .ordered_ci_workflow
                .as_deref()
                .is_some_and(|workflow| !workflow.trim().is_empty()),
        }
    }

    pub async fn trigger_batch(
        &self,
        batch: BatchId,
        revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        match self {
            HostCi::Depot(d) => d.trigger_batch(batch, revision).await,
            HostCi::GitHubActions(g) => g.trigger_batch(batch, revision).await,
        }
    }

    pub async fn failed_check_keys(&self, run: &CiRunId) -> Result<Vec<String>, EffectsError> {
        let mut checks = match self {
            Self::Depot(depot) => depot
                .per_job_results(run)
                .await?
                .into_iter()
                .filter(|job| job.status == "failed")
                .map(|job| job.job_key)
                .collect::<Vec<_>>(),
            Self::GitHubActions(github) => github.failed_ci_jobs(run).await?,
        };
        checks.sort();
        checks.dedup();
        Ok(checks)
    }

    pub async fn scoped_receipt_log(
        &self,
        run: &CiRunId,
        key: &str,
    ) -> Result<String, EffectsError> {
        match self {
            Self::Depot(depot) => depot.scoped_receipt_log(run, key).await,
            Self::GitHubActions(github) => github.scoped_receipt_log(run, key).await,
        }
    }

    pub async fn trigger_scoped_probe(
        &self,
        batch: BatchId,
        revision: &Revision,
        workflow: &str,
        checks: &str,
    ) -> Result<CiRunId, EffectsError> {
        match self {
            Self::Depot(depot) => {
                depot
                    .trigger_scoped_probe(batch, revision, workflow, checks)
                    .await
            }
            Self::GitHubActions(github) => {
                github
                    .trigger_scoped_probe(batch, revision, workflow, checks)
                    .await
            }
        }
    }

    pub async fn poll_until_complete(&self, run: &CiRunId) -> Result<CiStatus, EffectsError> {
        match self {
            HostCi::Depot(d) => d.poll_until_complete(run).await,
            HostCi::GitHubActions(g) => g.poll_until_complete(run).await,
        }
    }

    pub async fn poll_target_until_complete(
        &self,
        run: &CiRunId,
    ) -> Result<CiStatus, EffectsError> {
        match self {
            HostCi::Depot(d) => d.poll_until_complete(run).await,
            HostCi::GitHubActions(g) => g.poll_target_until_complete(run).await,
        }
    }

    pub async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        match self {
            HostCi::Depot(d) => d.fetch_run_log(run).await,
            HostCi::GitHubActions(g) => g.fetch_run_log(run).await,
        }
    }

    pub async fn trigger_ordered_tip_check(
        &self,
        revision: Revision,
        order: &str,
    ) -> Result<Option<CiRunId>, EffectsError> {
        match self {
            HostCi::Depot(d) => d.trigger_ordered_tip_check(revision, order).await,
            HostCi::GitHubActions(g) => g.trigger_ordered_tip_check(revision, order).await,
        }
    }

    pub async fn fetch_ordered_target_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        match self {
            HostCi::Depot(d) => d.fetch_ordered_target_log(run).await,
            HostCi::GitHubActions(g) => g.fetch_run_log(run).await,
        }
    }

    pub async fn trigger_tip_check(&self, revision: Revision) -> Result<CiRunId, EffectsError> {
        match self {
            HostCi::Depot(d) => d.trigger_tip_check(revision).await,
            HostCi::GitHubActions(g) => g.trigger_tip_check(revision).await,
        }
    }
}
