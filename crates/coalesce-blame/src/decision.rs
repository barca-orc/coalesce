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

/// Among a culprit set, reject the PR armed **last** (pair rule in fixture keys).
pub(crate) fn reject_from_culprit_set(culprits: &[u64], arming_order: &[u64]) -> Option<u64> {
    culprits
        .iter()
        .max_by_key(|p| arming_order.iter().position(|x| x == *p).unwrap_or(0))
        .copied()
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
        return BatchOutcomeDecision {
            reject: Vec::new(),
            land: arming_order.to_vec(),
            retry: true,
        };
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

    let land: Vec<u64> = arming_order
        .iter()
        .copied()
        .filter(|p| !reject.contains(p))
        .collect();

    BatchOutcomeDecision {
        reject,
        land,
        retry: false,
    }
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
        assert_eq!(d.land, vec![1, 2]);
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
    fn pair_rejects_later_armed() {
        let d = decide_batch_outcome(
            &[101, 102, 103],
            &[FailureAnalysis {
                class: FailureClass::Real,
                cause: FailureCauseTag::PrPair,
                culprit_sets: vec![vec![101, 102]],
            }],
        );
        assert!(!d.retry);
        assert_eq!(d.reject, vec![102]);
        assert_eq!(d.land, vec![101, 103]);
    }
}
