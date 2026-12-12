//! Minimal host loop: snapshot persistence and land ack drain (tier B).

use crate::{
    Engine, EngineCommand, EngineEvent, EngineSnapshot, PullRequestId, StepResult,
};
use crate::error::EngineError;

/// Host-side wrapper around [`Engine`] for checkpoint/restart flows.
#[derive(Clone, Debug)]
pub struct HostRuntime {
    engine: Engine,
}

impl HostRuntime {
    pub fn new(engine: Engine) -> Self {
        Self { engine }
    }

    pub fn from_snapshot(snapshot: EngineSnapshot) -> Self {
        Self {
            engine: Engine::from_snapshot(snapshot),
        }
    }

    pub fn snapshot(&self) -> &EngineSnapshot {
        self.engine.snapshot()
    }

    pub fn land_merge_pending(&self) -> &[PullRequestId] {
        &self.engine.snapshot().land_merge_pending
    }

    pub fn step(&mut self, event: EngineEvent) -> Result<StepResult, EngineError> {
        self.engine.step(event)
    }

    /// Apply host merge acks for every PR the engine is waiting on after `LandTestedRevision`.
    pub fn drain_land_merge_acks(&mut self) -> Result<Vec<StepResult>, EngineError> {
        let pending: Vec<PullRequestId> = self.land_merge_pending().to_vec();
        let mut results = Vec::with_capacity(pending.len());
        for pr in pending {
            results.push(
                self.engine
                    .step(EngineEvent::MergeSucceeded { pr })?,
            );
        }
        Ok(results)
    }

    /// When `land_merge_pending` is non-empty, adapters must not start new speculative trees (A14).
    pub fn may_start_speculative_tree(&self) -> bool {
        self.land_merge_pending().is_empty()
    }

    pub fn pending_commands_require_land_before_formation(
        commands: &[EngineCommand],
        runtime: &HostRuntime,
    ) -> bool {
        if !runtime.may_start_speculative_tree() {
            return commands
                .iter()
                .any(|c| matches!(c, EngineCommand::StartBatch { .. }));
        }
        false
    }
}