use crate::ids::{BatchId, PullRequestId, Revision};
use serde::{Deserialize, Serialize};

/// Inputs to the engine. Effect adapters translate webhooks / polls into these.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EngineEvent {
    Enqueue {
        pr: PullRequestId,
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
