//! Derive failure analysis from **`case.json` observations + import blame** only.

use crate::blame::BlameResult;
use crate::case::BatchBlameCase;
use crate::decision::{FailureAnalysis, FailureCauseTag};
use crate::failure_classifier::FailureClass;
use crate::test_id::pytest_node_ids_match;

fn arming_index(order: &[u64], pr: u64) -> usize {
    order.iter().position(|p| *p == pr).unwrap_or(0)
}

/// Every batch PR whose solo-on-tip run failed this signal, in arming order.
fn solo_tip_prs_for_signal(case: &BatchBlameCase, failed: &str) -> Vec<u64> {
    case.arming_order
        .iter()
        .copied()
        .filter(|pr| solo_on_tip_lists_failure(case, *pr, failed))
        .collect()
}

/// The first PR (arming order) that failed this signal alone on the tip.
fn solo_tip_pr_for_signal(case: &BatchBlameCase, failed: &str) -> Option<u64> {
    solo_tip_prs_for_signal(case, failed).first().copied()
}

fn solo_on_tip_lists_failure(case: &BatchBlameCase, pr: u64, failed: &str) -> bool {
    case.observed
        .solo_on_tip_failed
        .get(&pr)
        .is_some_and(|f| f.iter().any(|x| pytest_node_ids_match(x, failed)))
}

pub(crate) fn leg_not_run_on_pr(case: &BatchBlameCase, failed: &str) -> Option<u64> {
    let pr = solo_tip_pr_for_signal(case, failed)?;
    let pr_legs = case.observed.legs_run_on_pr.get(&pr)?;
    let failed_leg = case.observed.legs.iter().find_map(|(name, glob)| {
        if failed.contains(glob.trim_end_matches('/').trim_end_matches('*'))
            || glob_contains_failure(glob, failed)
        {
            Some(name.as_str())
        } else {
            None
        }
    });
    let failed_leg = failed_leg?;
    if pr_legs.iter().any(|l| l == failed_leg) {
        return None;
    }
    Some(pr)
}

fn glob_contains_failure(glob: &str, failed: &str) -> bool {
    if glob.ends_with('/') {
        return failed.starts_with(glob) || failed.contains(glob.trim_end_matches('/'));
    }
    if glob.contains('*') {
        let prefix = glob.split('*').next().unwrap_or(glob);
        return failed.starts_with(prefix);
    }
    failed == glob
}

pub fn implicated_for_failure(blamed: &[BlameResult], failed: &str) -> Vec<u64> {
    blamed
        .iter()
        .find(|b| b.failure == failed)
        .map(|b| b.implicated_prs.clone())
        .unwrap_or_default()
}

pub fn analyze_failure_from_evidence(
    case: &BatchBlameCase,
    failed: &str,
    implicated: &[u64],
) -> FailureAnalysis {
    let retry_passed = (case.observed.deterministic == Some(false)).then_some(true);
    let class = case.observed.failure_class_for(failed, retry_passed);

    let cause = if case
        .observed
        .develop_failed
        .iter()
        .any(|f| pytest_node_ids_match(f, failed))
    {
        FailureCauseTag::DevelopRed
    } else if class == FailureClass::Flake {
        FailureCauseTag::Flake
    } else if leg_not_run_on_pr(case, failed).is_some() {
        FailureCauseTag::LegNotRunOnPr
    } else if let Some(pr) = solo_tip_pr_for_signal(case, failed) {
        if case.arming_order.len() == 1 || implicated.is_empty() || implicated.contains(&pr) {
            if !case.observed.batch_env.is_empty() {
                FailureCauseTag::OwnFailure
            } else {
                FailureCauseTag::StaleBase
            }
        } else {
            FailureCauseTag::PrPair
        }
    } else if implicated.len() == 1
        && solo_on_tip_lists_failure(case, implicated[0], failed)
        && !case.observed.batch_env.is_empty()
    {
        FailureCauseTag::OwnFailure
    } else if implicated.len() == 1 && solo_on_tip_lists_failure(case, implicated[0], failed) {
        FailureCauseTag::StaleBase
    } else if implicated.len() >= 2 || implicated.is_empty() || case.arming_order.len() > 1 {
        FailureCauseTag::PrPair
    } else {
        FailureCauseTag::OwnFailure
    };

    let culprit_sets = infer_culprit_sets(case, failed, implicated, cause);
    FailureAnalysis {
        class,
        cause,
        culprit_sets,
    }
}

fn infer_culprit_sets(
    case: &BatchBlameCase,
    failed: &str,
    implicated: &[u64],
    cause: FailureCauseTag,
) -> Vec<Vec<u64>> {
    if matches!(cause, FailureCauseTag::DevelopRed | FailureCauseTag::Flake) {
        return Vec::new();
    }
    if let Some(pr) = leg_not_run_on_pr(case, failed) {
        return vec![vec![pr]];
    }
    let solo = solo_tip_prs_for_signal(case, failed);
    if !solo.is_empty() {
        return solo.into_iter().map(|pr| vec![pr]).collect();
    }
    if implicated.len() >= 2 {
        if let Some(set) = pair_culprit_with_recorded_runs(case, failed, implicated) {
            return vec![set];
        }
        return Vec::new();
    }
    if implicated.len() == 1 {
        let pr = implicated[0];
        if solo_on_tip_lists_failure(case, pr, failed) || case.arming_order.len() == 1 {
            return vec![vec![pr]];
        }
        return Vec::new();
    }
    Vec::new()
}

/// Both PRs pass alone on the tip for this failure, and the batch still fails with them implicated.
fn pair_culprit_with_recorded_runs(
    case: &BatchBlameCase,
    failed: &str,
    implicated: &[u64],
) -> Option<Vec<u64>> {
    if implicated.len() < 2 {
        return None;
    }
    let all_pass_alone_on_tip = implicated.iter().all(|pr| {
        case.observed.solo_on_tip_failed.contains_key(pr)
            && !solo_on_tip_lists_failure(case, *pr, failed)
    });
    if !all_pass_alone_on_tip {
        return None;
    }
    let mut set: Vec<u64> = implicated.to_vec();
    set.sort_by_key(|p| arming_index(&case.arming_order, *p));
    Some(set)
}

pub fn analyze_batch_from_blame(
    case: &BatchBlameCase,
    blamed: &[BlameResult],
) -> Vec<FailureAnalysis> {
    case.observed
        .batch_failed
        .iter()
        .map(|failed| {
            let implicated = implicated_for_failure(blamed, failed);
            analyze_failure_from_evidence(case, failed, &implicated)
        })
        .collect()
}
