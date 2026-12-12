//! CI log text and a port to **fetch** it. Parsing lives in `coalesce-parser` / `coalesce-blame`.

use crate::EffectsError;
use async_trait::async_trait;
use coalesce_engine::BatchId;
use serde::{Deserialize, Serialize};

use crate::ci::CiRunId;

/// Opaque CI stdout/stderr (already downloaded). No host-specific fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCiLog {
    pub text: String,
}

impl RawCiLog {
    pub fn from_text(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// Fetches log blobs from the CI host (GitHub Actions, Depot, Buildkite, …).
#[async_trait]
pub trait CiLogPort: Send + Sync {
    async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError>;

    /// Optional keyed by batch when the host never exposed a stable `CiRunId` to callers.
    async fn fetch_batch_log(&self, batch: BatchId) -> Result<RawCiLog, EffectsError> {
        let _ = batch;
        Err(EffectsError::Ci(
            "fetch_batch_log not implemented for this connector".into(),
        ))
    }
}
