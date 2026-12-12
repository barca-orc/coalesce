use crate::ids::{BatchId, PullRequestId, Revision};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum QueueItemStatus {
    /// Waiting for a slot in the active batch window.
    Pending,
    /// Waiting for a bisect probe ahead of this PR (not eligible for normal formation).
    BisectHeld,
    /// Part of a batch currently building or under CI.
    InBatch { batch: BatchId },
    /// CI passed; host may merge (effect layer performs the merge).
    ReadyToMerge,
    /// Landed on the target branch.
    Merged,
    /// Removed from the queue (failed CI, conflict, manual dequeue, etc.).
    Evicted { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub pr: PullRequestId,
    pub status: QueueItemStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BatchStatus {
    Forming,
    /// Synthetic merge revision pushed; CI should run against `revision`.
    Testing {
        revision: Revision,
    },
    Passed,
    Failed {
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub id: BatchId,
    pub pull_requests: Vec<PullRequestId>,
    pub status: BatchStatus,
}
