use crate::ids::{BatchId, PullRequestId, Revision};
use crate::machine::CiFailureKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum QueueItemStatus {
    /// Waiting for a slot in the active batch window.
    Pending,
    /// Armed but PR-level checks / approval not satisfied (catalog #1).
    WaitingForPrerequisites,
    /// `depends_on` PRs are not enqueued, ordered ahead, or merged yet (catalog #19–20).
    WaitingForDependencies,
    /// Waiting for a bisect probe ahead of this PR (not eligible for normal formation).
    BisectHeld,
    /// Batch failed; waiting for successor tests before bisect/evict (`catalog #45`).
    PendingFailure {
        reason: String,
        kind: CiFailureKind,
        hold_successors: u32,
        mates: Vec<PullRequestId>,
    },
    /// Part of a batch currently building or under CI.
    InBatch { batch: BatchId },
    /// Bisect probe passed CI (must not land until normal batch path).
    ReadyToMerge,
    /// Batch CI passed; wait for ordered `LandTestedRevision` (catalog #25).
    ReadyToLand { batch: BatchId },
    /// Landed on the target branch.
    Merged,
    /// Removed from the queue (failed CI, conflict, manual dequeue, etc.).
    Evicted { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub pr: PullRequestId,
    pub status: QueueItemStatus,
    /// Higher values are merged before lower (hotfix / priority lanes).
    #[serde(default)]
    pub priority: u32,
    /// PR-level CI was skipped; integration runs only in merge queue (A1 waived).
    #[serde(default)]
    pub integration_deferred: bool,
    /// Zuul-style `Depends-On` edges: this PR must land after these PRs (catalog #19–20).
    #[serde(default)]
    pub depends_on: Vec<PullRequestId>,
    /// Logical merge lane; batches never mix lanes (catalog #13).
    #[serde(default)]
    pub lane: String,
    /// When `Some(1)`, PR is always tested in a solo batch (catalog #24).
    #[serde(default)]
    pub max_batch_size_override: Option<usize>,
    /// Must increase after eviction to re-enqueue unchanged code (catalog #47).
    #[serde(default)]
    pub arm_generation: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BatchStatus {
    Forming,
    /// Synthetic merge revision pushed; CI should run against `revision`.
    Testing {
        revision: Revision,
    },
    Passed {
        revision: Revision,
    },
    Failed {
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub id: BatchId,
    /// PRs this batch owns for queue status and landing (`members`).
    pub pull_requests: Vec<PullRequestId>,
    /// Earlier queue PRs merged into the speculative tree only (parallel CI); not batch members.
    #[serde(default)]
    pub speculative_base: Vec<PullRequestId>,
    pub status: BatchStatus,
    /// When true, `fill_forming_batch` must not add more PRs (start already emitted).
    #[serde(default)]
    pub formation_closed: bool,
    /// Bisect probe batches use separate CI capacity (catalog #44).
    #[serde(default)]
    pub is_bisect_probe: bool,
    /// `StartBatch` already emitted for this forming batch (idempotent adapters).
    #[serde(default)]
    pub start_dispatched: bool,
    /// `LandTestedRevision` already emitted for this passed batch.
    #[serde(default)]
    pub land_dispatched: bool,
    /// Target tip the batch was built and tested against (land only while this matches).
    #[serde(default)]
    pub tested_base_revision: Option<Revision>,
}

impl Batch {
    /// PRs that define queue-order position for land/invalidation (base + members).
    pub fn queue_scope_prs(&self) -> Vec<PullRequestId> {
        self.speculative_base
            .iter()
            .chain(self.pull_requests.iter())
            .copied()
            .collect()
    }
}
