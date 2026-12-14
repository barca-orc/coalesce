//! Batch outcome: reject, land, retry — after classification and culprit identification.

use crate::failure_classifier::FailureClass;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureCauseTag {
    DevelopRed,
    Flake,
    StaleBase,
    PrPair,
    OwnFailure,
    LegNotRunOnPr,
    Unknown,
}

impl FailureCauseTag {
    pub fn parse(cause: &str) -> Self {
        match cause {
            "develop_red" => Self::DevelopRed,
            "flake" => Self::Flake,
            "stale_base" => Self::StaleBase,
            "pr_pair" => Self::PrPair,
            "own_failure" => Self::OwnFailure,
            "leg_not_run_on_pr" => Self::LegNotRunOnPr,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FailureAnalysis {
    pub class: FailureClass,
    pub cause: FailureCauseTag,
    /// Minimal PR sets that reproduce on the tip (from bisect / keys).
    pub culprit_sets: Vec<Vec<u64>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchOutcomeDecision {
    pub reject: Vec<u64>,
    pub land: Vec<u64>,
    pub retry: bool,
}

/// Reject and land must be disjoint; flake retry must not list landed PRs.
pub fn sanitize_batch_outcome(
    mut decision: BatchOutcomeDecision,
    arming_order: &[u64],
) -> BatchOutcomeDecision {
    decision.reject.sort_unstable();
    decision.reject.dedup();
    if decision.retry {
        decision.reject.clear();
        decision.land.clear();
        return decision;
    }
    let reject: BTreeSet<u64> = decision.reject.iter().copied().collect();
    if reject.is_empty() {
        return decision;
    }
    decision.land = arming_order
        .iter()
        .copied()
        .filter(|p| !reject.contains(p))
        .collect();
    decision
}

/// Reject only when the culprit set is a single PR (isolating or leg evidence).
pub fn reject_from_culprit_set(culprits: &[u64], arming_order: &[u64]) -> Option<u64> {
    let _ = arming_order;
    match culprits.len() {
        0 => None,
        1 => Some(culprits[0]),
        _ => None,
    }
}

pub fn decide_batch_outcome(
    arming_order: &[u64],
    failures: &[FailureAnalysis],
) -> BatchOutcomeDecision {
    if failures.is_empty() {
        return BatchOutcomeDecision {
            reject: Vec::new(),
            land: arming_order.to_vec(),
            retry: false,
        };
    }

    if failures.iter().any(|f| f.cause == FailureCauseTag::Flake)
        || failures.iter().all(|f| f.class == FailureClass::Flake)
    {
        return sanitize_batch_outcome(
            BatchOutcomeDecision {
                reject: Vec::new(),
                land: Vec::new(),
                retry: true,
            },
            arming_order,
        );
    }

    let mut reject: BTreeSet<u64> = BTreeSet::new();

    for f in failures {
        if f.class.rejects_nobody() && f.cause == FailureCauseTag::DevelopRed {
            continue;
        }
        if f.cause == FailureCauseTag::DevelopRed {
            continue;
        }
        let Some(set) = f.culprit_sets.first() else {
            continue;
        };
        if let Some(pr) = reject_from_culprit_set(set, arming_order) {
            reject.insert(pr);
        }
    }

    let reject: Vec<u64> = reject.into_iter().collect();
    if reject.is_empty()
        && failures.iter().any(|f| {
            f.class == FailureClass::Real
                && f.culprit_sets.is_empty()
                && !matches!(
                    f.cause,
                    FailureCauseTag::DevelopRed | FailureCauseTag::Flake
                )
        })
    {
        return BatchOutcomeDecision {
            reject: Vec::new(),
            land: Vec::new(),
            retry: false,
        };
    }

    sanitize_batch_outcome(
        BatchOutcomeDecision {
            reject,
            land: Vec::new(),
            retry: false,
        },
        arming_order,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flake_retries_everyone() {
        let d = decide_batch_outcome(
            &[1, 2],
            &[FailureAnalysis {
                class: FailureClass::Flake,
                cause: FailureCauseTag::Flake,
                culprit_sets: vec![],
            }],
        );
        assert!(d.retry);
        assert!(d.reject.is_empty());
        assert!(d.land.is_empty());
    }

    #[test]
    fn sanitize_clears_land_on_retry_with_stale_reject() {
        let d = sanitize_batch_outcome(
            BatchOutcomeDecision {
                reject: vec![2],
                land: vec![1, 2],
                retry: true,
            },
            &[1, 2],
        );
        assert!(d.reject.is_empty() && d.land.is_empty() && d.retry);
    }

    #[test]
    fn no_evidence_defers_to_bisect() {
        let d = decide_batch_outcome(
            &[101, 102],
            &[FailureAnalysis {
                class: FailureClass::Real,
                cause: FailureCauseTag::PrPair,
                culprit_sets: vec![],
            }],
        );
        assert!(!d.retry);
        assert!(d.reject.is_empty());
        assert!(d.land.is_empty());
    }

    #[test]
    fn pair_culprit_set_defers_without_singleton_evidence() {
        let d = decide_batch_outcome(
            &[101, 102, 103],
            &[FailureAnalysis {
                class: FailureClass::Real,
                cause: FailureCauseTag::PrPair,
                culprit_sets: vec![vec![101, 102]],
            }],
        );
        assert!(!d.retry);
        assert!(d.reject.is_empty());
        assert!(d.land.is_empty());
    }
}
