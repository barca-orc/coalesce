//! Adapter-facing contracts encoded as types and checks (A14 land-before-tree).

use crate::state::EngineSnapshot;
use crate::EngineCommand;

/// Effect commands that must not run while a prior land is still awaiting merge ack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdapterContractViolation {
    LandBeforeTree,
}

impl EngineCommand {
    /// Starts a new speculative merge tree on the host VCS.
    pub fn starts_speculative_tree(&self) -> bool {
        matches!(self, EngineCommand::StartBatch { .. })
    }
}

impl EngineSnapshot {
    /// True when [`EngineCommand::StartBatch`] must be deferred (catalog A14).
    pub fn land_blocks_speculative_tree(&self) -> bool {
        !self.land_merge_pending.is_empty()
    }
}

/// Whether the effects layer may execute `command` given current engine snapshot.
pub fn adapter_may_execute(
    command: &EngineCommand,
    snapshot: &EngineSnapshot,
) -> Result<(), AdapterContractViolation> {
    if command.starts_speculative_tree() && snapshot.land_blocks_speculative_tree() {
        return Err(AdapterContractViolation::LandBeforeTree);
    }
    Ok(())
}

/// A command that passed [`adapter_may_execute`] for a specific snapshot (A14).
pub struct AdapterApprovedCommand {
    pub command: EngineCommand,
}

impl AdapterApprovedCommand {
    pub fn new(
        command: EngineCommand,
        snapshot: &EngineSnapshot,
    ) -> Result<Self, AdapterContractViolation> {
        adapter_may_execute(&command, snapshot)?;
        Ok(Self { command })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatchId, Engine, EngineConfig, EngineEvent, PullRequestId, Revision};

    #[test]
    fn start_batch_blocked_while_land_pending() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("r".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();
        let snap = engine.snapshot().clone();
        let cmd = EngineCommand::StartBatch {
            batch: BatchId(9),
            pull_requests: vec![PullRequestId(2)],
            base_revision: snap.target_head_revision.clone(),
        };
        assert_eq!(
            adapter_may_execute(&cmd, &snap),
            Err(AdapterContractViolation::LandBeforeTree)
        );
        assert!(AdapterApprovedCommand::new(cmd, &snap).is_err());
    }

    #[test]
    fn approved_command_when_land_clear() {
        let snap = Engine::new(EngineConfig::default()).snapshot().clone();
        let cmd = EngineCommand::StartBatch {
            batch: BatchId(0),
            pull_requests: vec![PullRequestId(1)],
            base_revision: snap.target_head_revision.clone(),
        };
        assert!(AdapterApprovedCommand::new(cmd, &snap).is_ok());
    }
}
