use crate::{BoxFuture, EffectsError};
use async_trait::async_trait;
use coalesce_engine::{BatchId, PullRequestId, Revision};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PullRequestHead {
    pub pr: PullRequestId,
    pub revision: Revision,
}

#[derive(Clone, Debug)]
pub struct MergeRefSpec {
    pub batch: BatchId,
    pub pull_requests: Vec<PullRequestId>,
    /// Branch tip the speculative merge must be based on (engine A14).
    pub base_revision: Revision,
}

#[derive(Clone, Debug)]
pub struct LandSpec {
    pub batch: BatchId,
    pub revision: Revision,
    pub pull_requests: Vec<PullRequestId>,
}

/// Version-control operations (GitHub, GitLab, …).
#[async_trait]
pub trait VcsPort: Send + Sync {
    async fn create_speculative_merge(&self, spec: MergeRefSpec) -> Result<Revision, EffectsError>;

    async fn merge_pull_request(&self, pr: PullRequestId) -> Result<(), EffectsError>;

    fn fetch_pull_request_head(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<PullRequestHead, EffectsError>>;
}
