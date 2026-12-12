//! GitHub: VCS, Actions CI, PR metadata, and workflow logs.

mod config;

pub use config::GitHubConfig;

use async_trait::async_trait;
use coalesce_effects::{
    CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, MergeRefSpec, PullRequestHead, PullRequestPort,
    RawCiLog, VcsPort,
};
use coalesce_engine::{BatchId, PullRequestId, Revision};
use coalesce_parser::ChangedFiles;
use coalesce_effects::BoxFuture;

/// GitHub App / token-backed connector (API wiring lands in follow-up PRs).
#[derive(Clone, Debug)]
pub struct GitHubConnector {
    pub config: GitHubConfig,
}

impl GitHubConnector {
    pub fn new(config: GitHubConfig) -> Self {
        Self { config }
    }

    fn not_wired(feature: &str) -> EffectsError {
        EffectsError::Vcs(format!(
            "GitHubConnector::{feature} not implemented — add Octokit/`gh api` client here"
        ))
    }
}

#[async_trait]
impl VcsPort for GitHubConnector {
    async fn create_speculative_merge(&self, _spec: MergeRefSpec) -> Result<Revision, EffectsError> {
        Err(Self::not_wired("create_speculative_merge"))
    }

    async fn merge_pull_request(&self, _pr: PullRequestId) -> Result<(), EffectsError> {
        Err(Self::not_wired("merge_pull_request"))
    }

    fn fetch_pull_request_head(
        &self,
        _pr: PullRequestId,
    ) -> BoxFuture<'_, Result<PullRequestHead, EffectsError>> {
        Box::pin(async { Err(Self::not_wired("fetch_pull_request_head")) })
    }
}

#[async_trait]
impl CiPort for GitHubConnector {
    async fn trigger_batch(
        &self,
        _batch: BatchId,
        _revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        Err(EffectsError::Ci(
            "GitHubConnector::trigger_batch not implemented".into(),
        ))
    }

    fn poll_until_complete(&self, _run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        Box::pin(async {
            Err(EffectsError::Ci(
                "GitHubConnector::poll_until_complete not implemented".into(),
            ))
        })
    }
}

#[async_trait]
impl CiLogPort for GitHubConnector {
    async fn fetch_run_log(&self, _run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        Err(EffectsError::Ci(
            "GitHubConnector::fetch_run_log not implemented (Actions log download)".into(),
        ))
    }
}

#[async_trait]
impl PullRequestPort for GitHubConnector {
    fn changed_files(&self, _pr: PullRequestId) -> BoxFuture<'_, Result<ChangedFiles, EffectsError>> {
        Box::pin(async {
            Err(EffectsError::Vcs(
                "GitHubConnector::changed_files not implemented (compare API)".into(),
            ))
        })
    }
}