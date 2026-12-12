//! [Depot](https://depot.dev) remote CI: trigger builds and fetch log streams.

mod config;

pub use config::DepotConfig;

use async_trait::async_trait;
use coalesce_effects::{
    BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, RawCiLog,
};
use coalesce_engine::{BatchId, Revision};

#[derive(Clone, Debug)]
pub struct DepotConnector {
    pub config: DepotConfig,
}

impl DepotConnector {
    pub fn new(config: DepotConfig) -> Self {
        Self { config }
    }
}

#[async_trait]
impl CiPort for DepotConnector {
    async fn trigger_batch(
        &self,
        _batch: BatchId,
        _revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        Err(EffectsError::Ci(
            "DepotConnector::trigger_batch not implemented".into(),
        ))
    }

    fn poll_until_complete(&self, _run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        Box::pin(async {
            Err(EffectsError::Ci(
                "DepotConnector::poll_until_complete not implemented".into(),
            ))
        })
    }
}

#[async_trait]
impl CiLogPort for DepotConnector {
    async fn fetch_run_log(&self, _run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        Err(EffectsError::Ci(
            "DepotConnector::fetch_run_log not implemented".into(),
        ))
    }

    async fn fetch_batch_log(&self, _batch: BatchId) -> Result<RawCiLog, EffectsError> {
        Err(EffectsError::Ci(
            "DepotConnector::fetch_batch_log not implemented".into(),
        ))
    }
}