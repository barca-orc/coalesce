//! Explicit queue item and batch states with documented transitions.
//!
//! See `docs/engine-assumptions.md` for modeling assumptions (pre-queue CI,
//! interaction vs single-PR failures, etc.).

use crate::ids::PullRequestId;
use crate::queue::{BatchStatus, QueueItemStatus};
use serde::{Deserialize, Serialize};

/// Queue item states (mirrors [`QueueItemStatus`] for documentation and tests).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemState {
    Pending,
    InBatch,
    ReadyToMerge,
    Merged,
    Evicted,
}

impl From<&QueueItemStatus> for ItemState {
    fn from(status: &QueueItemStatus) -> Self {
        match status {
            QueueItemStatus::Pending => ItemState::Pending,
            QueueItemStatus::InBatch { .. } => ItemState::InBatch,
            QueueItemStatus::ReadyToMerge => ItemState::ReadyToMerge,
            QueueItemStatus::Merged => ItemState::Merged,
            QueueItemStatus::Evicted { .. } => ItemState::Evicted,
        }
    }
}

/// Batch lifecycle states.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchState {
    Forming,
    Testing,
    Passed,
    Failed,
}

impl From<&BatchStatus> for BatchState {
    fn from(status: &BatchStatus) -> Self {
        match status {
            BatchStatus::Forming => BatchState::Forming,
            BatchStatus::Testing { .. } => BatchState::Testing,
            BatchStatus::Passed => BatchState::Passed,
            BatchStatus::Failed { .. } => BatchState::Failed,
        }
    }
}

/// How to interpret a multi-PR batch CI failure.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CiFailureKind {
    /// Combined revision failed; callers assert pairwise / integration conflict (see A3).
    Interaction,
    #[default]
    Unknown,
}

/// Policy when a batch fails CI.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum BatchFailurePolicy {
    /// Evict every PR in the batch.
    #[default]
    EvictAll,
    /// On `Interaction` failures with 2+ PRs: solo-retest queue head, evict the rest (see A4).
    FavorQueueHeadOnInteraction,
}

/// Outcome of handling a failed batch (pure decision, no mutation).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchFailureResolution {
    pub batch_reason: String,
    /// PR that should re-enter the pending pool for a solo batch.
    pub favor_head: Option<PullRequestId>,
    /// PRs to evict with this reason.
    pub evictions: Vec<(PullRequestId, String)>,
}

pub fn resolve_batch_failure(
    pull_requests: &[PullRequestId],
    reason: &str,
    kind: CiFailureKind,
    policy: BatchFailurePolicy,
) -> BatchFailureResolution {
    let interaction_split = policy == BatchFailurePolicy::FavorQueueHeadOnInteraction
        && kind == CiFailureKind::Interaction
        && pull_requests.len() > 1;

    if interaction_split {
        let head = pull_requests[0];
        let eviction_reason =
            format!("interaction failure in batch; queue favors earlier PR ({head}); {reason}");
        let evictions = pull_requests[1..]
            .iter()
            .copied()
            .map(|pr| (pr, eviction_reason.clone()))
            .collect();
        return BatchFailureResolution {
            batch_reason: reason.to_owned(),
            favor_head: Some(head),
            evictions,
        };
    }

    BatchFailureResolution {
        batch_reason: reason.to_owned(),
        favor_head: None,
        evictions: pull_requests
            .iter()
            .copied()
            .map(|pr| (pr, reason.to_owned()))
            .collect(),
    }
}

/// Named transitions for fixtures / golden tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    Enqueue,
    Dequeue,
    BatchFormed,
    BatchTesting,
    BatchPassed,
    BatchFailedEvictAll,
    BatchFailedInteractionSplit,
    ReadyToMerge,
    Merged,
    Evicted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_split_favors_head() {
        let resolution = resolve_batch_failure(
            &[PullRequestId(1), PullRequestId(2)],
            "api incompatibility",
            CiFailureKind::Interaction,
            BatchFailurePolicy::FavorQueueHeadOnInteraction,
        );
        assert_eq!(resolution.favor_head, Some(PullRequestId(1)));
        assert_eq!(resolution.evictions.len(), 1);
        assert_eq!(resolution.evictions[0].0, PullRequestId(2));
    }

    #[test]
    fn unknown_failure_evicts_all_even_with_favor_policy() {
        let resolution = resolve_batch_failure(
            &[PullRequestId(1), PullRequestId(2)],
            "flaky",
            CiFailureKind::Unknown,
            BatchFailurePolicy::FavorQueueHeadOnInteraction,
        );
        assert_eq!(resolution.favor_head, None);
        assert_eq!(resolution.evictions.len(), 2);
    }
}
