use crate::ids::{BatchId, PullRequestId, Revision};
use crate::machine::CiFailureKind;
use serde::{Deserialize, Serialize};

/// Inputs to the engine. Effect adapters translate webhooks / polls into these.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EngineEvent {
    Enqueue {
        pr: PullRequestId,
        #[serde(default)]
        priority: u32,
        #[serde(default)]
        integration_deferred: bool,
        #[serde(default = "default_true")]
        prerequisites_met: bool,
        #[serde(default)]
        depends_on: Vec<PullRequestId>,
    },
    /// PR became eligible after checks / approval (catalog #1).
    PrerequisitesMet {
        pr: PullRequestId,
    },
    /// Start CI on the current forming batch even if below `max_batch_size`.
    FlushBatchFormation,
    /// Effects timer fired while waiting for more PRs to fill a batch (catalog #17).
    FormationDeadlineElapsed,
    /// Speculative merge tree could not include `drop_pr`; later PR stays queued (catalog #22).
    BatchTreeConflict {
        batch: BatchId,
        drop_pr: PullRequestId,
        reason: String,
    },
    Dequeue {
        pr: PullRequestId,
        reason: String,
    },
    /// Effect layer finished creating the speculative merge revision.
    BatchRevisionReady {
        batch: BatchId,
        revision: Revision,
    },
    BatchCiPassed {
        batch: BatchId,
    },
    BatchCiFailed {
        batch: BatchId,
        reason: String,
        #[serde(default)]
        kind: CiFailureKind,
    },
    MergeSucceeded {
        pr: PullRequestId,
    },
    MergeFailed {
        pr: PullRequestId,
        reason: String,
    },
    /// Target branch moved forward (e.g. external merge); engine may rebase batches.
    TargetBranchAdvanced {
        revision: Revision,
    },
    /// Clear halt after repeated batch failures (catalog #48).
    ResumeQueue,
    /// When true, batches may test but must not merge (catalog #61).
    SetLandFreeze {
        frozen: bool,
    },
    /// When false, pause new batches and CI retries (catalog #67).
    SetCiAvailable {
        available: bool,
    },
}

fn default_true() -> bool {
    true
}
