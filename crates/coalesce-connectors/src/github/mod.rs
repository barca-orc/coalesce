//! GitHub: VCS, Actions CI, PR metadata, and workflow logs.

mod client;
mod config;

pub use config::GitHubConfig;

use async_trait::async_trait;
use client::GitHubClient as Api;
use coalesce_effects::{
    BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, MergeRefSpec, NotifyPort,
    PullRequestHead, PullRequestPort, RawCiLog, VcsPort,
};
use coalesce_engine::QueueItemStatus;
use coalesce_engine::reconcile::HostArmedPullRequest;
use coalesce_engine::{BatchId, EngineSnapshot, PullRequestId, Revision};
use std::collections::BTreeSet;
use coalesce_parser::ChangedFiles;
use std::path::PathBuf;
use std::sync::Arc;

/// Pull request suitable for [`HostReconcileView::armed_pull_requests`].
#[derive(Clone, Debug)]
pub struct GitHubArmedPullRequest {
    pub armed: HostArmedPullRequest,
    pub head_sha: Revision,
    pub checks_green: bool,
}

#[derive(Clone)]
pub struct GitHubConnector {
    config: GitHubConfig,
    client: Arc<Api>,
}

impl GitHubConnector {
    pub fn new(config: GitHubConfig) -> Result<Self, EffectsError> {
        Ok(Self {
            client: Arc::new(Api::new(config.clone())?),
            config,
        })
    }

    pub fn config(&self) -> &GitHubConfig {
        &self.config
    }

    pub async fn target_branch_tip(&self) -> Result<Revision, EffectsError> {
        self.client.target_branch_tip().await
    }

    /// PRs the engine still tracks as landing but GitHub already merged into the target branch.
    pub async fn merged_pull_requests_for_snapshot(
        &self,
        snapshot: &EngineSnapshot,
    ) -> Result<Vec<PullRequestId>, EffectsError> {
        let mut candidates: BTreeSet<u64> = snapshot
            .land_merge_pending
            .iter()
            .map(|p| p.0)
            .collect();
        for item in &snapshot.queue {
            if matches!(
                item.status,
                QueueItemStatus::ReadyToLand { .. } | QueueItemStatus::ReadyToMerge
            ) {
                candidates.insert(item.pr.0);
            }
        }
        let mut merged = Vec::new();
        for pr in candidates {
            if self.client.pull_merged_on_target(pr).await? {
                merged.push(PullRequestId(pr));
            }
        }
        merged.sort_by_key(|p| p.0);
        Ok(merged)
    }

    pub async fn list_armed_pull_requests(&self) -> Result<Vec<GitHubArmedPullRequest>, EffectsError> {
        let mut out = Vec::new();
        for row in self.client.list_open_pulls().await? {
            let pr = PullRequestId(row.number);
            let head_sha = self.client.pull_head_sha(row.number).await?;
            let checks_green = self
                .client
                .combined_status_ok(head_sha.0.as_str())
                .await
                .unwrap_or(false);
            let prerequisites_met = row.mergeable_state.as_deref() != Some("dirty");
            out.push(GitHubArmedPullRequest {
                armed: HostArmedPullRequest {
                    pr,
                    priority: 0,
                    lane: String::new(),
                    integration_deferred: false,
                    prerequisites_met,
                    depends_on: Vec::new(),
                    arm_generation: 0,
                },
                head_sha,
                checks_green,
            });
        }
        out.sort_by_key(|a| a.armed.pr.0);
        Ok(out)
    }

    pub async fn post_rejection_comment(
        &self,
        pr: PullRequestId,
        reason: &str,
    ) -> Result<(), EffectsError> {
        self.client
            .post_issue_comment(pr.0, &format!("**Merge queue:** rejected — {reason}"))
            .await
    }

    fn batch_ref_name(&self, batch: BatchId) -> String {
        format!("{}{}", self.config.batch_ref_prefix, batch.0)
    }

    fn not_wired(feature: &str) -> EffectsError {
        EffectsError::Ci(format!(
            "GitHubConnector::{feature} not implemented — wire Actions dispatch in backlog #9 follow-up"
        ))
    }
}

#[async_trait]
impl VcsPort for GitHubConnector {
    async fn create_speculative_merge(&self, spec: MergeRefSpec) -> Result<Revision, EffectsError> {
        let ref_name = self.batch_ref_name(spec.batch);
        self.client
            .create_branch_ref(&ref_name, spec.base_revision.0.as_str())
            .await?;
        // Multi-PR tree build on the batch ref is host/git work; CI runs at branch tip.
        Ok(spec.base_revision)
    }

    async fn merge_pull_request(
        &self,
        pr: PullRequestId,
        expected_revision: Option<&Revision>,
    ) -> Result<(), EffectsError> {
        let sha = expected_revision.map(|r| r.0.as_str());
        self.client.merge_pull(pr.0, sha).await
    }

    fn fetch_pull_request_head(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<PullRequestHead, EffectsError>> {
        let client = Arc::clone(&self.client);
        Box::pin(async move {
            let revision = client.pull_head_sha(pr.0).await?;
            Ok(PullRequestHead { pr, revision })
        })
    }
}

#[async_trait]
impl CiPort for GitHubConnector {
    async fn trigger_batch(
        &self,
        _batch: BatchId,
        _revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        Err(Self::not_wired("trigger_batch"))
    }

    fn poll_until_complete(&self, _run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        Box::pin(async { Err(Self::not_wired("poll_until_complete")) })
    }
}

#[async_trait]
impl CiLogPort for GitHubConnector {
    async fn fetch_run_log(&self, _run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        Err(Self::not_wired("fetch_run_log"))
    }
}

#[async_trait]
impl PullRequestPort for GitHubConnector {
    fn changed_files(&self, pr: PullRequestId) -> BoxFuture<'_, Result<ChangedFiles, EffectsError>> {
        let client = Arc::clone(&self.client);
        Box::pin(async move {
            let paths = client.pull_changed_paths(pr.0).await?;
            Ok(ChangedFiles::from_paths(paths.into_iter().map(PathBuf::from)))
        })
    }
}

#[async_trait]
impl NotifyPort for GitHubConnector {
    async fn queue_evicted(&self, pr: PullRequestId, reason: &str) -> Result<(), EffectsError> {
        self.post_rejection_comment(pr, reason).await
    }
}
