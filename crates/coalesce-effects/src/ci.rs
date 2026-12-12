use crate::{BoxFuture, EffectsError};
use async_trait::async_trait;
use coalesce_engine::{BatchId, Revision};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CiRunId(pub String);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CiStatus {
    Passed,
    Failed {
        reason: String,
    },
    Cancelled {
        reason: String,
    },
    /// Infra flake; merge-queue may retry before treating as a hard failure.
    Transient {
        reason: String,
    },
}

#[async_trait]
pub trait CiPort: Send + Sync {
    async fn trigger_batch(
        &self,
        batch: BatchId,
        revision: Revision,
    ) -> Result<CiRunId, EffectsError>;

    fn poll_until_complete(&self, run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>>;
}
