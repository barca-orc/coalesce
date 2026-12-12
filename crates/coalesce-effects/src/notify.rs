use crate::EffectsError;
use async_trait::async_trait;
use coalesce_engine::PullRequestId;

#[async_trait]
pub trait NotifyPort: Send + Sync {
    async fn queue_evicted(&self, pr: PullRequestId, reason: &str) -> Result<(), EffectsError>;
}
