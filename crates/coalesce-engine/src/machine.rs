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
            QueueItemStatus::Pending
            | QueueItemStatus::BisectHeld
            | QueueItemStatus::WaitingForPrerequisites
            | QueueItemStatus::WaitingForDependencies
            | QueueItemStatus::PendingFailure { .. } => ItemState::Pending,
            QueueItemStatus::InBatch { .. } => ItemState::InBatch,
            QueueItemStatus::ReadyToMerge | QueueItemStatus::ReadyToLand { .. } => {
                ItemState::ReadyToMerge
            }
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
            BatchStatus::Passed { .. } => BatchState::Passed,
            BatchStatus::Failed { .. } => BatchState::Failed,
        }
    }
}

/// How to interpret a batch CI failure.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CiFailureKind {
    Interaction,
    /// Infra flake; may retry before treating as hard failure.
    Transient,
    /// Tip/base branch already failing; do not blame queued PRs (catalog #41).
    BrokenBase,
    #[default]
    Unknown,
}

/// Policy when a batch fails CI.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum BatchFailurePolicy {
    /// Evict every PR in the batch (no bisection, no interaction favor).
    EvictAll,
    /// `Interaction` → favor queue head; `Unknown` multi-PR → binary bisect (default product policy).
    #[default]
    #[serde(rename = "standard")]
    Standard,
    /// Only interaction split; unknown multi-PR still evicts all.
    FavorQueueHeadOnInteraction,
    /// Only bisect on unknown multi-PR; interaction evicts all.
    BisectOnUnknown,
}

/// Pure decision from `resolve_batch_failure`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BatchFailureAction {
    Evict(Vec<(PullRequestId, String)>),
    FavorHead {
        head: PullRequestId,
        evictions: Vec<(PullRequestId, String)>,
    },
    /// Test `probe` next; after it passes, test `defer` segments in order (binary search).
    Bisect {
        probe: Vec<PullRequestId>,
        defer: Vec<Vec<PullRequestId>>,
    },
    /// Single-PR unknown failure: validate target tip before evicting the queue head.
    ValidateTip,
}

/// Split ordered PR list for binary bisection (left = first half).
pub fn bisect_split(pull_requests: &[PullRequestId]) -> (Vec<PullRequestId>, Vec<PullRequestId>) {
    let mid = pull_requests.len() / 2;
    (pull_requests[..mid].to_vec(), pull_requests[mid..].to_vec())
}

pub fn resolve_batch_failure(
    pull_requests: &[PullRequestId],
    reason: &str,
    kind: CiFailureKind,
    policy: BatchFailurePolicy,
) -> BatchFailureAction {
    let favor_interaction = matches!(
        policy,
        BatchFailurePolicy::Standard | BatchFailurePolicy::FavorQueueHeadOnInteraction
    );
    if favor_interaction && kind == CiFailureKind::Interaction && pull_requests.len() > 1 {
        let head = pull_requests[0];
        let eviction_reason =
            format!("interaction failure in batch; queue favors earlier PR ({head}); {reason}");
        let evictions = pull_requests[1..]
            .iter()
            .copied()
            .map(|pr| (pr, eviction_reason.clone()))
            .collect();
        return BatchFailureAction::FavorHead { head, evictions };
    }

    let bisect_unknown = matches!(
        policy,
        BatchFailurePolicy::Standard | BatchFailurePolicy::BisectOnUnknown
    );
    if bisect_unknown && matches!(kind, CiFailureKind::Unknown) && pull_requests.len() > 1 {
        let (probe, right) = bisect_split(pull_requests);
        let defer = if right.is_empty() {
            Vec::new()
        } else {
            vec![right]
        };
        return BatchFailureAction::Bisect { probe, defer };
    }

    BatchFailureAction::Evict(
        pull_requests
            .iter()
            .copied()
            .map(|pr| (pr, reason.to_owned()))
            .collect(),
    )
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
    BatchFailedBisect,
    ReadyToMerge,
    Merged,
    Evicted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_split_favors_head() {
        let action = resolve_batch_failure(
            &[PullRequestId(1), PullRequestId(2)],
            "api incompatibility",
            CiFailureKind::Interaction,
            BatchFailurePolicy::Standard,
        );
        assert!(matches!(
            action,
            BatchFailureAction::FavorHead {
                head: PullRequestId(1),
                ..
            }
        ));
    }

    #[test]
    fn unknown_multi_standard_bisects() {
        let action = resolve_batch_failure(
            &[
                PullRequestId(1),
                PullRequestId(2),
                PullRequestId(3),
                PullRequestId(4),
            ],
            "red",
            CiFailureKind::Unknown,
            BatchFailurePolicy::Standard,
        );
        match action {
            BatchFailureAction::Bisect { probe, defer } => {
                assert_eq!(probe, vec![PullRequestId(1), PullRequestId(2)]);
                assert_eq!(defer, vec![vec![PullRequestId(3), PullRequestId(4)]]);
            }
            _ => panic!("expected bisect"),
        }
    }

    #[test]
    fn unknown_solo_evicts() {
        let action = resolve_batch_failure(
            &[PullRequestId(9)],
            "red",
            CiFailureKind::Unknown,
            BatchFailurePolicy::Standard,
        );
        assert!(matches!(action, BatchFailureAction::Evict(_)));
    }
}
