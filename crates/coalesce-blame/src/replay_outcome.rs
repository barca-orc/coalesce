//! Replay scoring: single-PR outcomes, import-only reject guard, deferred bisect simulation.

use crate::blame::BlameResult;
use crate::case::BatchBlameCase;
use crate::decision::{
    decide_batch_outcome, reject_from_culprit_set, BatchOutcomeDecision, FailureAnalysis,
    FailureCauseTag,
};
use crate::evidence::{analyze_failure_from_evidence, implicated_for_failure, leg_not_run_on_pr};
use crate::failure_classifier::FailureClass;
use crate::test_id::pytest_node_ids_match;
use std::collections::BTreeSet;

fn is_defer(d: &BatchOutcomeDecision) -> bool {
    d.reject.is_empty() && d.land.is_empty() && !d.retry
}

fn leg_not_run_implicates_pr(case: &BatchBlameCase, reject_pr: u64, failed: &str) -> bool {
    leg_not_run_on_pr(case, failed) == Some(reject_pr)
}

fn solo_lists_failure(case: &BatchBlameCase, pr: u64, failed: &str) -> bool {
    case.observed
        .solo_on_tip_failed
        .get(&pr)
        .is_some_and(|fs| fs.iter().any(|f| pytest_node_ids_match(f, failed)))
}

fn import_implicated_for_pr(blamed: &[BlameResult], failed: &str, pr: u64) -> bool {
    blamed
        .iter()
        .find(|b| b.failure == failed)
        .is_some_and(|b| b.implicated_prs.contains(&pr))
}

/// Reject on this failure is allowed only with tip/solo confirmation, culprit-set evidence, or non-import blame.
fn reject_confirmed_for_failure(
    case: &BatchBlameCase,
    blamed: &[BlameResult],
    failed: &str,
    reject_pr: u64,
    cause: FailureCauseTag,
    analysis: Option<&FailureAnalysis>,
) -> bool {
    if matches!(cause, FailureCauseTag::DevelopRed | FailureCauseTag::Flake) {
        return false;
    }
    if case.arming_order.len() > 1 && !solo_lists_failure(case, reject_pr, failed) {
        if analysis.is_some_and(|a| {
            a.culprit_sets
                .iter()
                .any(|set| reject_from_culprit_set(set, &case.arming_order) == Some(reject_pr))
        }) {
            return true;
        }
        return cause == FailureCauseTag::LegNotRunOnPr
            && leg_not_run_implicates_pr(case, reject_pr, failed);
    }
    if cause == FailureCauseTag::LegNotRunOnPr {
        return solo_lists_failure(case, reject_pr, failed)
            || leg_not_run_implicates_pr(case, reject_pr, failed);
    }
    if solo_lists_failure(case, reject_pr, failed) {
        return true;
    }
    if cause == FailureCauseTag::OwnFailure || cause == FailureCauseTag::StaleBase {
        return true;
    }
    if analysis.is_some_and(|a| a.culprit_sets.iter().any(|set| set.contains(&reject_pr))) {
        if cause == FailureCauseTag::PrPair && case.arming_order.len() > 1 {
            let implicated = implicated_for_failure(blamed, failed);
            if implicated.len() < 2
                && !solo_lists_failure(case, reject_pr, failed)
                && analysis.is_some_and(|a| a.class == FailureClass::Flake)
            {
                return false;
            }
        }
        return true;
    }
    if cause == FailureCauseTag::Unknown {
        if solo_lists_failure(case, reject_pr, failed) {
            return true;
        }
        if !import_implicated_for_pr(blamed, failed, reject_pr) {
            return false;
        }
        if let Some(a) = analysis {
            if !a.culprit_sets.is_empty()
                && a.culprit_sets.iter().all(|set| !set.contains(&reject_pr))
            {
                return false;
            }
        }
        return solo_lists_failure(case, reject_pr, failed);
    }
    false
}

fn batch_has_unlinked_real_failure(
    case: &BatchBlameCase,
    blamed: &[BlameResult],
    analyses: &[FailureAnalysis],
) -> bool {
    case.observed
        .batch_failed
        .iter()
        .enumerate()
        .any(|(idx, failed)| {
            let implicated = implicated_for_failure(blamed, failed);
            if !implicated.is_empty() {
                return false;
            }
            let Some(analysis) = analyses.get(idx) else {
                return true;
            };
            if matches!(
                analysis.cause,
                FailureCauseTag::DevelopRed
                    | FailureCauseTag::Flake
                    | FailureCauseTag::LegNotRunOnPr
            ) || analysis.class == FailureClass::Flake
            {
                return false;
            }
            analysis.culprit_sets.is_empty()
        })
}

pub fn decide_with_replay_rules(
    case: &BatchBlameCase,
    analyses: &[FailureAnalysis],
    blamed: &[BlameResult],
) -> BatchOutcomeDecision {
    if case.arming_order.len() == 1 {
        if let Some(d) = single_pr_batch_outcome(case, analyses, blamed) {
            return d;
        }
    }

    let base = decide_batch_outcome(&case.arming_order, analyses);
    if case.arming_order.len() > 1
        && batch_has_unlinked_real_failure(case, blamed, analyses)
        && base.reject.is_empty()
        && !base.retry
    {
        return BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: false,
        };
    }
    if !base.reject.is_empty()
        && case.arming_order.len() > 1
        && batch_has_unlinked_real_failure(case, blamed, analyses)
    {
        return BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: false,
        };
    }
    if is_defer(&base) {
        if let Some(simulated) = simulate_deferred_outcome(case, analyses, blamed) {
            return simulated;
        }
    }

    filter_import_only_rejects(case, blamed, analyses, base)
}

fn single_pr_batch_outcome(
    case: &BatchBlameCase,
    analyses: &[FailureAnalysis],
    blamed: &[BlameResult],
) -> Option<BatchOutcomeDecision> {
    let pr = case.arming_order[0];
    let failures: Vec<&str> = case
        .observed
        .batch_failed
        .iter()
        .map(String::as_str)
        .collect();

    if failures.is_empty() {
        return Some(BatchOutcomeDecision {
            reject: vec![],
            land: case.arming_order.clone(),
            retry: false,
        });
    }

    let all_red_base = failures
        .iter()
        .all(|f| case.observed.develop_failed.iter().any(|d| d == *f));
    if all_red_base {
        return Some(BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: false,
        });
    }

    let solo_fails: BTreeSet<&str> = case
        .observed
        .solo_on_tip_failed
        .get(&pr)
        .map(|v| v.iter().map(String::as_str).collect())
        .unwrap_or_default();

    let pr_fails_alone = failures.iter().any(|f| solo_fails.contains(*f));
    if pr_fails_alone {
        if analyses
            .iter()
            .any(|a| a.class == FailureClass::Flake || a.cause == FailureCauseTag::Flake)
        {
            return Some(BatchOutcomeDecision {
                reject: vec![],
                land: vec![],
                retry: true,
            });
        }
        return Some(BatchOutcomeDecision {
            reject: vec![pr],
            land: vec![],
            retry: false,
        });
    }

    for (idx, failed) in failures.iter().enumerate() {
        let implicated = implicated_for_failure(blamed, failed);
        let analysis = analyses.get(idx);
        if implicated == [pr] {
            if let Some(analysis) = analysis {
                if reject_confirmed_for_failure(
                    case,
                    blamed,
                    failed,
                    pr,
                    analysis.cause,
                    Some(analysis),
                ) {
                    return Some(BatchOutcomeDecision {
                        reject: vec![pr],
                        land: vec![],
                        retry: false,
                    });
                }
            }
        }
    }

    if analyses.iter().any(|a| a.class == FailureClass::Flake) {
        return Some(BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: true,
        });
    }

    Some(BatchOutcomeDecision {
        reject: vec![],
        land: vec![],
        retry: false,
    })
}

fn simulate_deferred_outcome(
    case: &BatchBlameCase,
    analyses: &[FailureAnalysis],
    blamed: &[BlameResult],
) -> Option<BatchOutcomeDecision> {
    for failed in &case.observed.batch_failed {
        if case.observed.develop_failed.iter().any(|d| d == failed) {
            continue;
        }
        let solo: Vec<u64> = case
            .observed
            .solo_on_tip_failed
            .iter()
            .filter(|(_, fs)| fs.iter().any(|f| f == failed))
            .map(|(p, _)| *p)
            .collect();
        if solo.len() == 1 {
            let reject = solo[0];
            let land: Vec<u64> = case
                .arming_order
                .iter()
                .copied()
                .filter(|p| *p != reject)
                .collect();
            let mut decision = BatchOutcomeDecision {
                reject: vec![reject],
                land,
                retry: false,
            };
            decision = filter_import_only_rejects(case, blamed, analyses, decision);
            if !is_defer(&decision) {
                return Some(decision);
            }
        }
    }

    for analysis in analyses {
        if analysis.cause == FailureCauseTag::DevelopRed {
            return Some(BatchOutcomeDecision {
                reject: vec![],
                land: case.arming_order.clone(),
                retry: false,
            });
        }
    }
    None
}

fn filter_import_only_rejects(
    case: &BatchBlameCase,
    blamed: &[BlameResult],
    analyses: &[FailureAnalysis],
    mut decision: BatchOutcomeDecision,
) -> BatchOutcomeDecision {
    if decision.reject.is_empty() {
        return decision;
    }
    let mut allowed = BTreeSet::new();
    for (idx, failed) in case.observed.batch_failed.iter().enumerate() {
        let analysis = analyses.get(idx);
        let cause = analysis
            .map(|a| a.cause)
            .unwrap_or(FailureCauseTag::Unknown);
        for pr in &decision.reject {
            if reject_confirmed_for_failure(case, blamed, failed, *pr, cause, analysis) {
                allowed.insert(*pr);
            }
        }
    }
    if allowed.len() < decision.reject.len() {
        decision.reject.retain(|p| allowed.contains(p));
        decision.land = case
            .arming_order
            .iter()
            .copied()
            .filter(|p| !decision.reject.contains(p))
            .collect();
        if decision.reject.is_empty() && decision.land.is_empty() {
            decision = simulate_deferred_outcome(case, analyses, blamed).unwrap_or(decision);
        }
    }
    decision
}

/// Recompute analyses with current observed (after job overlay).
pub fn analyses_from_blame(case: &BatchBlameCase, blamed: &[BlameResult]) -> Vec<FailureAnalysis> {
    case.observed
        .batch_failed
        .iter()
        .map(|failed| {
            let implicated = implicated_for_failure(blamed, failed);
            analyze_failure_from_evidence(case, failed, &implicated)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blame::BlameResult;
    use crate::case::{BatchBlameCase, ObservedFailures, PullRequestMeta};
    use crate::decision::FailureCauseTag;
    use std::path::PathBuf;

    fn minimal_case(observed: ObservedFailures, order: Vec<u64>) -> BatchBlameCase {
        BatchBlameCase {
            id: "t".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: order.clone(),
            prs: vec![PullRequestMeta {
                number: order[0],
                title: String::new(),
                changed_files: vec![PathBuf::from("pkg/a.py")],
            }],
            observed,
            materialize: Default::default(),
        }
    }

    #[test]
    fn single_pr_red_base_does_not_defer() {
        let case = minimal_case(
            ObservedFailures {
                batch_failed: vec!["tests/a.py::test_x".into()],
                develop_failed: vec!["tests/a.py::test_x".into()],
                ..Default::default()
            },
            vec![101],
        );
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![101],
        }];
        let analyses = analyses_from_blame(&case, &blamed);
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(d.reject.is_empty() && d.land.is_empty() && !d.retry);
    }

    #[test]
    fn import_only_reject_stripped() {
        let case = BatchBlameCase {
            id: "multi".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1, 2],
            prs: vec![],
            observed: ObservedFailures {
                batch_failed: vec!["tests/a.py::test_x".into()],
                ..Default::default()
            },
            materialize: Default::default(),
        };
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![2],
        }];
        let analyses = vec![FailureAnalysis {
            class: FailureClass::Real,
            cause: FailureCauseTag::Unknown,
            culprit_sets: vec![vec![1]],
        }];
        let base = BatchOutcomeDecision {
            reject: vec![2],
            land: vec![1],
            retry: false,
        };
        let d = filter_import_only_rejects(&case, &blamed, &analyses, base);
        assert!(
            d.reject.is_empty(),
            "import-only reject {:?} should defer",
            d.reject
        );
    }

    #[test]
    fn unknown_reject_requires_import_blame_not_inverse() {
        let case = BatchBlameCase {
            id: "two-pr".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![10, 20],
            prs: vec![],
            observed: ObservedFailures {
                batch_failed: vec!["tests/a.py::test_x".into()],
                ..Default::default()
            },
            materialize: Default::default(),
        };
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![10],
        }];
        let analyses = vec![FailureAnalysis {
            class: FailureClass::Real,
            cause: FailureCauseTag::Unknown,
            culprit_sets: vec![vec![10]],
        }];
        let base = BatchOutcomeDecision {
            reject: vec![20],
            land: vec![10],
            retry: false,
        };
        let d = filter_import_only_rejects(&case, &blamed, &analyses, base);
        assert!(
            d.reject.is_empty(),
            "must not keep reject for PR not import-blamed: {:?}",
            d.reject
        );
    }
}
