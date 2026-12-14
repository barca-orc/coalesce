//! Which CI backend backs `RunCi` (Depot vs GitHub Actions).

use coalesce_connectors::{DepotConnector, GitHubConnector};
use coalesce_effects::{CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, RawCiLog};
use coalesce_engine::{BatchId, Revision};

pub enum HostCi<'a> {
    Depot(&'a DepotConnector),
    GitHubActions(&'a GitHubConnector),
}

impl<'a> HostCi<'a> {
    fn configured_ordered_workflow(&self) -> Option<&str> {
        match self {
            Self::Depot(depot) => depot.ordered_ci_workflow(),
            Self::GitHubActions(github) => github.config().ordered_ci_workflow.as_deref(),
        }
        .filter(|workflow| !workflow.trim().is_empty())
    }

    pub fn has_ordered_ci_workflow(&self) -> bool {
        self.configured_ordered_workflow().is_some()
    }

    pub async fn ordered_workflow(&self, github: &GitHubConnector) -> Option<String> {
        if let Some(workflow) = self.configured_ordered_workflow() {
            return Some(workflow.to_owned());
        }
        if matches!(self, Self::GitHubActions(_)) && github.config().ci_workflow.is_none() {
            return None;
        }
        let directory = match self {
            Self::Depot(_) => ".depot/workflows",
            Self::GitHubActions(_) => ".github/workflows",
        };
        let name = "coalesce-ordered-target.yml";
        match github
            .file_exists_on_target(&format!("{directory}/{name}"))
            .await
        {
            Ok(exists) => exists.then(|| name.to_owned()),
            Err(error) => {
                tracing::warn!(%error, "could not rediscover ordered target CI");
                None
            }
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

    pub async fn trigger_ordered_workflow(
        &self,
        workflow: &str,
        revision: Revision,
        order: &str,
    ) -> Result<CiRunId, EffectsError> {
        match self {
            Self::Depot(depot) => {
                depot
                    .trigger_ordered_workflow(workflow, revision, order)
                    .await
            }
            Self::GitHubActions(github) => {
                github
                    .trigger_ordered_workflow(workflow, revision, order)
                    .await
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_connectors::GitHubConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn ordered_workflow_discovery_recovers_without_recreating_the_connector() {
        let server = MockServer::start().await;
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ci_workflow: Some("batch.yml".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        let ci = HostCi::GitHubActions(&github);
        let workflow_path =
            "/repos/acme/queue/contents/.github/workflows/coalesce-ordered-target.yml";
        {
            let _transient = Mock::given(method("GET"))
                .and(path(workflow_path))
                .respond_with(ResponseTemplate::new(502))
                .mount_as_scoped(&server)
                .await;
            assert_eq!(ci.ordered_workflow(&github).await, None);
        }
        Mock::given(method("GET"))
            .and(path(workflow_path))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"type": "file"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(
            ci.ordered_workflow(&github).await.as_deref(),
            Some("coalesce-ordered-target.yml")
        );
    }
}
