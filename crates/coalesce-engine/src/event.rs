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
    },
    /// Start CI on the current forming batch even if below `max_batch_size`.
    FlushBatchFormation,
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
}
