//! In-memory ports for integration tests and local simulations.

use async_trait::async_trait;
use coalesce_effects::{
    BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, MergeRefSpec, NotifyPort,
    PullRequestHead, PullRequestPort, RawCiLog, VcsPort,
};
use coalesce_engine::{BatchId, PullRequestId, Revision};
use coalesce_parser::ChangedFiles;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct MemoryConnector {
    inner: Arc<Mutex<MemoryState>>,
}

#[derive(Default)]
struct MemoryState {
    logs_by_run: HashMap<String, String>,
    logs_by_batch: HashMap<u32, String>,
    changed_files: HashMap<u64, ChangedFiles>,
    next_revision: u64,
    ci_outcomes: HashMap<String, CiStatus>,
}

impl MemoryConnector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_run_log(self, run: &str, text: impl Into<String>) -> Self {
        self.inner
            .lock()
            .expect("memory connector lock")
            .logs_by_run
            .insert(run.to_string(), text.into());
        self
    }

    pub fn with_batch_log(self, batch: BatchId, text: impl Into<String>) -> Self {
        self.inner
            .lock()
            .expect("memory connector lock")
            .logs_by_batch
            .insert(batch.0, text.into());
        self
    }

    pub fn with_changed_files(self, pr: PullRequestId, files: ChangedFiles) -> Self {
        self.inner
            .lock()
            .expect("memory connector lock")
            .changed_files
            .insert(pr.0, files);
        self
    }

    pub fn with_ci_outcome(self, run: &str, status: CiStatus) -> Self {
        self.inner
            .lock()
            .expect("memory connector lock")
            .ci_outcomes
            .insert(run.to_string(), status);
        self
    }
}

#[async_trait]
impl VcsPort for MemoryConnector {
    async fn create_speculative_merge(
        &self,
        _spec: MergeRefSpec,
    ) -> Result<Revision, EffectsError> {
        let mut state = self.inner.lock().expect("memory connector lock");
        state.next_revision += 1;
        Ok(Revision(state.next_revision.to_string()))
    }

    async fn merge_pull_request(
        &self,
        _pr: PullRequestId,
        _expected_revision: Option<&Revision>,
    ) -> Result<(), EffectsError> {
        Ok(())
    }

    fn fetch_pull_request_head(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<PullRequestHead, EffectsError>> {
        Box::pin(async move {
            Ok(PullRequestHead {
                pr,
                revision: Revision(format!("pr-{}", pr.0)),
            })
        })
    }
}

#[async_trait]
impl CiPort for MemoryConnector {
    async fn trigger_batch(
        &self,
        batch: BatchId,
        _revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        Ok(CiRunId(format!("memory-run-{}", batch.0)))
    }

    fn poll_until_complete(&self, run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        let inner = Arc::clone(&self.inner);
        let run_id = run.0.clone();
        Box::pin(async move {
            let state = inner.lock().expect("memory connector lock");
            Ok(state
                .ci_outcomes
                .get(&run_id)
                .cloned()
                .unwrap_or(CiStatus::Passed))
        })
    }
}

#[async_trait]
impl CiLogPort for MemoryConnector {
    async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        let state = self.inner.lock().expect("memory connector lock");
        state
            .logs_by_run
            .get(&run.0)
            .cloned()
            .map(RawCiLog::from_text)
            .ok_or_else(|| EffectsError::Ci(format!("no log for run {}", run.0)))
    }

    async fn fetch_batch_log(&self, batch: BatchId) -> Result<RawCiLog, EffectsError> {
        let state = self.inner.lock().expect("memory connector lock");
        state
            .logs_by_batch
            .get(&batch.0)
            .cloned()
            .map(RawCiLog::from_text)
            .ok_or_else(|| EffectsError::Ci(format!("no log for batch {}", batch.0)))
    }
}

#[async_trait]
impl PullRequestPort for MemoryConnector {
    fn changed_files(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<ChangedFiles, EffectsError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let state = inner.lock().expect("memory connector lock");
            state
                .changed_files
                .get(&pr.0)
                .cloned()
                .ok_or_else(|| EffectsError::Vcs(format!("no changed files for pr {}", pr.0)))
        })
    }
}

#[async_trait]
impl NotifyPort for MemoryConnector {
    async fn queue_message(&self, _pr: PullRequestId, _reason: &str) -> Result<(), EffectsError> {
        Ok(())
    }

    async fn queue_evicted(&self, _pr: PullRequestId, _reason: &str) -> Result<(), EffectsError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_effects::{ci_failure_events, BatchFailureContext};

    #[tokio::test]
    async fn memory_ci_failure_can_attach_attribution() {
        let conn = MemoryConnector::new()
            .with_ci_outcome(
                "memory-run-1",
                CiStatus::Failed {
                    reason: "tests failed".into(),
                },
            )
            .with_run_log("memory-run-1", "FAILED test_foo.py::test_bar");

        let run = CiRunId("memory-run-1".into());
        let ctx = BatchFailureContext {
            suspect_prs: vec![PullRequestId(101), PullRequestId(102)],
            ..Default::default()
        };
        let events = ci_failure_events(
            &conn,
            &conn,
            BatchId(1),
            Revision("rev".into()),
            &run,
            coalesce_engine::CiFailureKind::Unknown,
            Some(ctx),
        )
        .await
        .expect("events");

        assert_eq!(events.len(), 1);
        let coalesce_engine::EngineEvent::BatchCiFailed {
            culprit_belief,
            failure_evidence,
            ..
        } = &events[0]
        else {
            panic!("expected BatchCiFailed");
        };
        assert!(culprit_belief.is_some());
        assert!(failure_evidence.is_some());
    }
}
