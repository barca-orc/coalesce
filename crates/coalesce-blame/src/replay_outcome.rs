//! Replay scoring: single-PR outcomes, import-only reject guard, deferred bisect simulation.

use crate::blame::BlameResult;
use crate::case::BatchBlameCase;
use crate::decision::{
    decide_batch_outcome, sanitize_batch_outcome, BatchOutcomeDecision, FailureAnalysis,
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
        let implicated = implicated_for_failure(blamed, failed);
        if implicated.len() == 1 && implicated[0] == reject_pr {
            return solo_lists_failure(case, reject_pr, failed);
        }
        if cause == FailureCauseTag::PrPair {
            return solo_lists_failure(case, reject_pr, failed);
        }
        return cause == FailureCauseTag::LegNotRunOnPr
            && (solo_lists_failure(case, reject_pr, failed)
                || leg_not_run_implicates_pr(case, reject_pr, failed));
    }
    if cause == FailureCauseTag::LegNotRunOnPr {
        return solo_lists_failure(case, reject_pr, failed)
            || leg_not_run_implicates_pr(case, reject_pr, failed);
    }
    if solo_lists_failure(case, reject_pr, failed) {
        return true;
    }
    if matches!(
        cause,
        FailureCauseTag::OwnFailure | FailureCauseTag::StaleBase
    ) {
        return case.arming_order.len() == 1 || solo_lists_failure(case, reject_pr, failed);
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
    let d = require_known_target(case, decide_unguarded(case, analyses, blamed));
    land_only_when_every_failure_is_explained(analyses, d)
}

/// A reject does not clear the rest of the batch while some real failure has no rejected
/// culprit: land nobody, so the others are tested again.
fn land_only_when_every_failure_is_explained(
    analyses: &[FailureAnalysis],
    mut d: BatchOutcomeDecision,
) -> BatchOutcomeDecision {
    if d.land.is_empty() || d.reject.is_empty() {
        return d;
    }
    let reject: BTreeSet<u64> = d.reject.iter().copied().collect();
    let unexplained = analyses
        .iter()
        .any(|a| !a.needs_no_culprit() && !a.explained_by(&reject));
    if unexplained {
        d.land.clear();
    }
    d
}

/// With no recorded target result, a batch failure may be the target's own: reject and land
/// nobody (a retry may stand) until the target has an explicit pass or failure.
fn require_known_target(case: &BatchBlameCase, d: BatchOutcomeDecision) -> BatchOutcomeDecision {
    if case.observed.target_known() {
        return d;
    }
    BatchOutcomeDecision {
        reject: vec![],
        land: vec![],
        retry: d.retry,
    }
}

fn decide_unguarded(
    case: &BatchBlameCase,
    analyses: &[FailureAnalysis],
    blamed: &[BlameResult],
) -> BatchOutcomeDecision {
    if case.arming_order.len() == 1 {
        if let Some(d) = single_pr_batch_outcome(case, analyses, blamed) {
            if !d.reject.is_empty()
                && graph_clears_pr(case, blamed, case.arming_order[0])
                && !case
                    .observed
                    .batch_failed
                    .iter()
                    .all(|failed| case.observed.target_passed_in_pr_order_for(failed))
            {
                return BatchOutcomeDecision {
                    reject: vec![],
                    land: vec![],
                    retry: false,
                };
            }
            let d = strip_order_dependent_target_rejects(case, &d);
            return sanitize_batch_outcome(d, &case.arming_order);
        }
    }

    if let Some(d) = multi_pr_outcome_from_isolating_runs(case, analyses, blamed) {
        let d = filter_import_only_rejects(case, blamed, analyses, d);
        let d = strip_order_dependent_target_rejects(case, &d);
        return sanitize_batch_outcome(d, &case.arming_order);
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

    let mut decision = filter_import_only_rejects(case, blamed, analyses, base);
    decision = strip_order_dependent_target_rejects(case, &decision);
    sanitize_batch_outcome(decision, &case.arming_order)
}

/// Target already failed this signal; a batchmate that only touched `tests/` did not introduce the bug.
fn strip_order_dependent_target_rejects(
    case: &BatchBlameCase,
    decision: &BatchOutcomeDecision,
) -> BatchOutcomeDecision {
    if decision.reject.is_empty() || decision.retry {
        return decision.clone();
    }
    let mut reject: Vec<u64> = decision
        .reject
        .iter()
        .copied()
        .filter(|pr| !reject_is_order_dependent_false_positive(case, *pr))
        .collect();
    reject.sort_unstable();
    if reject.is_empty() {
        return BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: false,
        };
    }
    BatchOutcomeDecision {
        reject,
        land: decision.land.clone(),
        retry: decision.retry,
    }
}

fn reject_is_order_dependent_false_positive(case: &BatchBlameCase, pr: u64) -> bool {
    let Some(meta) = case.prs.iter().find(|p| p.number == pr) else {
        return false;
    };
    if meta.changed_files.is_empty() || !meta.changed_files.iter().all(|f| f.starts_with("tests/"))
    {
        return false;
    }
    case.observed.batch_failed.iter().all(|failed| {
        case.observed
            .develop_failed
            .iter()
            .any(|d| pytest_node_ids_match(d, failed))
    })
}

fn multi_pr_outcome_from_isolating_runs(
    case: &BatchBlameCase,
    analyses: &[FailureAnalysis],
    blamed: &[BlameResult],
) -> Option<BatchOutcomeDecision> {
    let mut reject: BTreeSet<u64> = BTreeSet::new();
    for (idx, failed) in case.observed.batch_failed.iter().enumerate() {
        if case
            .observed
            .develop_failed
            .iter()
            .any(|d| pytest_node_ids_match(d, failed))
        {
            continue;
        }
        let solo_on_tip: Vec<u64> = case
            .observed
            .solo_on_tip_failed
            .iter()
            .filter(|(pr, fs)| {
                case.arming_order.contains(pr)
                    && fs.iter().any(|f| pytest_node_ids_match(f, failed))
            })
            .map(|(p, _)| *p)
            .collect();
        if solo_on_tip.is_empty() {
            continue;
        }
        let analysis = analyses.get(idx);
        let cause = analysis
            .map(|a| a.cause)
            .unwrap_or(FailureCauseTag::Unknown);
        if matches!(analysis.map(|a| a.class), Some(FailureClass::Flake))
            || matches!(cause, FailureCauseTag::Flake)
        {
            return Some(BatchOutcomeDecision {
                reject: vec![],
                land: vec![],
                retry: true,
            });
        }
        for reject_pr in solo_on_tip {
            if reject_confirmed_for_failure(case, blamed, failed, reject_pr, cause, analysis) {
                reject.insert(reject_pr);
            }
        }
    }
    if !reject.is_empty() {
        let reject: Vec<u64> = reject.into_iter().collect();
        return Some(BatchOutcomeDecision {
            reject,
            land: Vec::new(),
            retry: false,
        });
    }
    None
}

fn graph_clears_pr(case: &BatchBlameCase, blamed: &[BlameResult], pr: u64) -> bool {
    !case.observed.batch_failed.is_empty()
        && case.observed.batch_failed.iter().all(|failed| {
            blamed
                .iter()
                .find(|row| row.failure == *failed)
                .is_some_and(|row| row.eliminated_prs.contains(&pr))
        })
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

    // Repeated failure and a target result make this a candidate for rejection.
    // When the graph clears the PR, the caller also requires an order-matched pass.
    if case.observed.repeat_failed && case.observed.target_known() {
        return Some(BatchOutcomeDecision {
            reject: vec![pr],
            land: vec![],
            retry: false,
        });
    }

    // With one failure and a target result, retry a PR cleared by the graph once.
    if graph_clears_pr(case, blamed, pr) && case.observed.target_known() {
        return Some(BatchOutcomeDecision {
            reject: vec![],
            land: vec![],
            retry: true,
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
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        }
    }

    fn one_pr_own_failure(target: crate::case::TargetResult) -> BatchOutcomeDecision {
        let case = minimal_case(
            ObservedFailures {
                target,
                batch_failed: vec!["tests/a.py::test_x".into()],
                solo_on_tip_failed: [(101, vec!["tests/a.py::test_x".into()])].into(),
                ..Default::default()
            },
            vec![101],
        );
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![101],
            eliminated_prs: vec![],
            rank_details: vec![],
        }];
        let analyses = analyses_from_blame(&case, &blamed);
        decide_with_replay_rules(&case, &analyses, &blamed)
    }

    fn three_pr_case(
        batch_failed: &[&str],
        solo: &[(u64, &str)],
    ) -> (BatchBlameCase, Vec<FailureAnalysis>, Vec<BlameResult>) {
        let mut solo_on_tip_failed = std::collections::HashMap::new();
        for (pr, f) in solo {
            solo_on_tip_failed
                .entry(*pr)
                .or_insert_with(Vec::new)
                .push(f.to_string());
        }
        let case = BatchBlameCase {
            id: "three".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1, 2, 3],
            prs: vec![],
            observed: ObservedFailures {
                target: crate::case::TargetResult::Passed,
                batch_failed: batch_failed.iter().map(|s| s.to_string()).collect(),
                solo_on_tip_failed,
                ..Default::default()
            },
            materialize: Default::default(),
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let blamed: Vec<BlameResult> = batch_failed
            .iter()
            .map(|f| BlameResult {
                failure: f.to_string(),
                implicated_prs: vec![1, 2, 3],
                eliminated_prs: vec![],
                rank_details: vec![],
            })
            .collect();
        let analyses = analyses_from_blame(&case, &blamed);
        (case, analyses, blamed)
    }

    #[test]
    fn independently_failed_prs_are_rejected_in_every_batch_order() {
        let test = "tests/a.py::t";
        for solo in [vec![(1, test)], vec![(1, test), (2, test)]] {
            let expected_reject: Vec<_> = solo.iter().map(|(pr, _)| *pr).collect();
            let expected_land: Vec<_> =
                (1..=3).filter(|pr| !expected_reject.contains(pr)).collect();
            for order in [
                [1, 2, 3],
                [1, 3, 2],
                [2, 1, 3],
                [2, 3, 1],
                [3, 1, 2],
                [3, 2, 1],
            ] {
                let (mut case, _, blamed) = three_pr_case(&[test], &solo);
                case.arming_order = order.to_vec();
                let analyses = analyses_from_blame(&case, &blamed);
                let mut decision = decide_with_replay_rules(&case, &analyses, &blamed);
                decision.reject.sort_unstable();
                decision.land.sort_unstable();
                assert_eq!(decision.reject, expected_reject, "{order:?}");
                assert_eq!(decision.land, expected_land, "{order:?}");
            }
        }
    }

    #[test]
    fn pr_behind_an_unexplained_failure_does_not_land() {
        let (case, analyses, blamed) =
            three_pr_case(&["tests/a.py::t", "tests/b.py::u"], &[(1, "tests/a.py::t")]);
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert_eq!(d.reject, vec![1], "{d:?}");
        assert!(d.land.is_empty(), "{d:?}");
    }

    #[test]
    fn one_pr_the_graph_clears_is_retried_not_rejected() {
        let case = minimal_case(
            ObservedFailures {
                target: crate::case::TargetResult::Passed,
                batch_failed: vec!["tests/a.py::test_x".into()],
                solo_on_tip_failed: [(101, vec!["tests/a.py::test_x".into()])].into(),
                ..Default::default()
            },
            vec![101],
        );
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![],
            eliminated_prs: vec![101],
            rank_details: vec![],
        }];
        let analyses = analyses_from_blame(&case, &blamed);
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(d.reject.is_empty() && d.land.is_empty() && d.retry, "{d:?}");
    }

    #[test]
    fn graph_cleared_repeat_failure_requires_an_order_matched_target_pass() {
        let mut case = minimal_case(
            ObservedFailures {
                target: crate::case::TargetResult::Passed,
                batch_failed: vec!["tests/a.py::test_x".into()],
                repeat_failed: true,
                ..Default::default()
            },
            vec![101],
        );
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![],
            eliminated_prs: vec![101],
            rank_details: vec![],
        }];
        let analyses = analyses_from_blame(&case, &blamed);
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(is_defer(&d), "{d:?}");

        case.observed.target_passed_in_pr_order = vec!["tests/other.py::test_x".into()];
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(is_defer(&d), "{d:?}");

        case.observed.target_passed_in_pr_order = vec!["tests/a.py::test_x".into()];
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert_eq!(d.reject, vec![101], "{d:?}");

        case.observed.target_failed_in_pr_order = vec!["tests/a.py::test_x".into()];
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(is_defer(&d), "{d:?}");
    }

    #[test]
    fn graph_cleared_one_pr_with_no_target_result_defers() {
        let case = minimal_case(
            ObservedFailures {
                batch_failed: vec!["tests/a.py::test_x".into()],
                ..Default::default()
            },
            vec![101],
        );
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![],
            eliminated_prs: vec![101],
            rank_details: vec![],
        }];
        let analyses = analyses_from_blame(&case, &blamed);
        let d = decide_with_replay_rules(&case, &analyses, &blamed);
        assert!(
            d.reject.is_empty() && d.land.is_empty() && !d.retry,
            "{d:?}"
        );
    }

    #[test]
    fn unknown_target_rejects_nobody() {
        let d = one_pr_own_failure(crate::case::TargetResult::Unknown);
        assert!(d.reject.is_empty() && d.land.is_empty(), "{d:?}");
    }

    #[test]
    fn passed_target_allows_reject() {
        let d = one_pr_own_failure(crate::case::TargetResult::Passed);
        assert_eq!(d.reject, vec![101]);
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
            eliminated_prs: vec![],
            rank_details: vec![],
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
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![2],
            eliminated_prs: vec![],
            rank_details: vec![],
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
    fn order_dependent_target_strips_tests_only_reject() {
        let case = BatchBlameCase {
            id: "order".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1, 2],
            prs: vec![
                PullRequestMeta {
                    number: 1,
                    title: String::new(),
                    changed_files: vec![PathBuf::from("tests/test_new.py")],
                },
                PullRequestMeta {
                    number: 2,
                    title: String::new(),
                    changed_files: vec![PathBuf::from("shop/x.py")],
                },
            ],
            observed: ObservedFailures {
                batch_failed: vec!["tests/test_old.py::test_x".into()],
                develop_failed: vec!["tests/test_old.py::test_x".into()],
                ..Default::default()
            },
            materialize: Default::default(),
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let d = strip_order_dependent_target_rejects(
            &case,
            &BatchOutcomeDecision {
                reject: vec![1],
                land: vec![2],
                retry: false,
            },
        );
        assert!(d.reject.is_empty() && d.land.is_empty());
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
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let blamed = vec![BlameResult {
            failure: "tests/a.py::test_x".into(),
            implicated_prs: vec![10],
            eliminated_prs: vec![],
            rank_details: vec![],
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
