//! CI runs and minutes a failure decision costs, for scoring replay corpora on cost.
//!
//! Counted from what the decision and the engine would start, never from an answer key: the
//! culprit's place is unknown, so probes are the engine's worst case (rank budget, then
//! halving, then the last suspect alone).

use serde::Serialize;
use std::collections::BTreeSet;

/// Counts supported by recorded runs. An absent retry count leaves room for a projection.
#[derive(Clone, Copy, Debug, Default)]
pub struct RecordedRuns {
    pub batch_retries: Option<u32>,
    pub solo_retries: Option<u32>,
    pub target: u32,
}

/// What the replay knows about one batch failure when it scores cost.
#[derive(Clone, Debug, Default)]
pub struct RunAccountingInput<'a> {
    pub arming_order: &'a [u64],
    pub solo_run_prs: BTreeSet<u64>,
    pub failed_solo_prs: BTreeSet<u64>,
    pub recorded: RecordedRuns,
    pub batch_failed: bool,
    pub retry: bool,
    pub deferred: bool,
    pub rejected: bool,
    /// A repeated named solo failure can require two independent target passes.
    pub requires_target_confirmation: bool,
    pub ranked_probe_budget: u32,
    pub minutes_per_run: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RunAccounting {
    pub batch_runs: u32,
    /// All recorded and projected same-tree retries.
    pub retry_runs: u32,
    pub recorded_retry_runs: u32,
    pub projected_retry_runs: u32,
    pub recorded_solo_runs: u32,
    pub target_runs: u32,
    pub recorded_target_runs: u32,
    pub projected_target_runs: u32,
    pub projected_probe_runs: u32,
    pub total_runs: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<f64>,
}

fn ceil_log2(n: u32) -> u32 {
    if n <= 1 {
        0
    } else {
        32 - (n - 1).leading_zeros()
    }
}

/// Engine worst case to isolate one of `n` suspects: up to `budget` alone in rank order, then
/// halving down to one, then that one alone.
pub fn worst_case_probes(n: u32, budget: u32) -> u32 {
    match n {
        0 => 0,
        1 => 1,
        _ => {
            let ranked = budget.min(n - 1);
            ranked + ceil_log2(n - ranked) + 1
        }
    }
}

/// Include one same-tree retry for each projected failed probe. The graph can order the
/// probes but cannot remove a PR from the fallback cost. This projects one isolation round.
pub fn account_runs(input: &RunAccountingInput<'_>) -> RunAccounting {
    let multi_pr = input.arming_order.len() > 1;
    let recorded_solo_runs = if multi_pr {
        input
            .arming_order
            .iter()
            .filter(|pr| input.solo_run_prs.contains(pr))
            .count() as u32
    } else {
        0
    };
    let projected_probe_runs = if input.deferred && !input.retry && multi_pr {
        let unprobed = input.arming_order.len() as u32 - recorded_solo_runs;
        worst_case_probes(unprobed, input.ranked_probe_budget)
    } else {
        0
    };

    let recorded_retry_runs = input.recorded.batch_retries.unwrap_or_default()
        + input.recorded.solo_retries.unwrap_or_default();
    let projected_batch_retry = match input.recorded.batch_retries {
        Some(0) => input.retry,
        Some(_) => false,
        None => input.batch_failed || input.retry,
    };
    let projected_solo_retries = if multi_pr && input.recorded.solo_retries.is_none() {
        input
            .arming_order
            .iter()
            .filter(|pr| input.failed_solo_prs.contains(pr))
            .count() as u32
    } else {
        0
    };
    let projected_retry_runs =
        u32::from(projected_batch_retry) + projected_solo_retries + projected_probe_runs;
    let retry_runs = recorded_retry_runs + projected_retry_runs;

    let needed_target_runs = if input.rejected || (input.deferred && !input.retry) {
        // A shared failure checks the target before bisecting and again before eviction.
        let shared_validation = multi_pr && (projected_probe_runs > 0 || input.rejected);
        1 + u32::from(shared_validation || input.requires_target_confirmation)
    } else {
        0
    };
    let target_runs = input.recorded.target.max(needed_target_runs);
    let total_runs = 1 + retry_runs + recorded_solo_runs + target_runs + projected_probe_runs;
    RunAccounting {
        batch_runs: 1,
        retry_runs,
        recorded_retry_runs,
        projected_retry_runs,
        recorded_solo_runs,
        target_runs,
        recorded_target_runs: input.recorded.target,
        projected_target_runs: target_runs - input.recorded.target,
        projected_probe_runs,
        total_runs,
        minutes: input
            .minutes_per_run
            .filter(|m| m.is_finite() && *m >= 0.0)
            .map(|m| m * f64::from(total_runs)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(arming: &[u64]) -> RunAccountingInput<'_> {
        RunAccountingInput {
            arming_order: arming,
            ranked_probe_budget: 3,
            ..Default::default()
        }
    }

    #[test]
    fn worst_case_probe_bound() {
        assert_eq!(worst_case_probes(0, 3), 0);
        assert_eq!(worst_case_probes(1, 3), 1);
        assert_eq!(worst_case_probes(2, 3), 2);
        assert_eq!(worst_case_probes(4, 3), 4);
        assert_eq!(worst_case_probes(10, 3), 3 + 3 + 1);
    }

    #[test]
    fn decided_batch_costs_only_its_runs() {
        let mut i = input(&[1, 2, 3]);
        i.solo_run_prs = BTreeSet::from([2]);
        i.minutes_per_run = Some(10.0);
        let got = account_runs(&i);
        assert_eq!((got.total_runs, got.minutes), (2, Some(20.0)));
    }

    #[test]
    fn deferred_multi_pr_counts_probes_and_the_target_run() {
        let mut i = input(&[1, 2, 3, 4]);
        i.deferred = true;
        let got = account_runs(&i);
        assert_eq!(got.projected_probe_runs, 4);
        assert_eq!(got.target_runs, 2);
        assert_eq!(got.projected_retry_runs, 4);
        assert_eq!(got.total_runs, 11);
    }

    #[test]
    fn deferred_with_every_survivor_probed_needs_only_the_target() {
        let mut i = input(&[1, 2]);
        i.deferred = true;
        i.solo_run_prs = BTreeSet::from([1, 2]);
        let got = account_runs(&i);
        assert_eq!((got.projected_probe_runs, got.target_runs), (0, 1));
    }

    #[test]
    fn deferred_one_pr_batch_needs_a_target_run() {
        let mut i = input(&[7]);
        i.deferred = true;
        assert_eq!(account_runs(&i).total_runs, 2);
    }

    #[test]
    fn recorded_retries_and_target_runs_are_not_lost_or_counted_twice() {
        let mut i = input(&[7]);
        i.batch_failed = true;
        i.retry = true;
        i.recorded = RecordedRuns {
            batch_retries: Some(1),
            target: 1,
            ..Default::default()
        };
        i.minutes_per_run = Some(5.0);
        let got = account_runs(&i);
        assert_eq!(got.recorded_retry_runs, 1);
        assert_eq!(got.projected_retry_runs, 0);
        assert_eq!(got.recorded_target_runs, 1);
        assert_eq!(got.projected_target_runs, 0);
        assert_eq!((got.total_runs, got.minutes), (3, Some(15.0)));
    }

    #[test]
    fn shared_failure_reserves_reruns_for_all_failing_or_projected_runs() {
        let mut i = input(&[1, 2, 3, 4, 5]);
        i.batch_failed = true;
        i.deferred = true;
        i.solo_run_prs = BTreeSet::from([5]);
        i.failed_solo_prs = BTreeSet::from([5]);
        i.recorded.target = 1;
        let got = account_runs(&i);
        assert_eq!(got.projected_probe_runs, 4);
        assert_eq!(got.projected_retry_runs, 6);
        assert_eq!(got.projected_target_runs, 1);
        assert_eq!(got.total_runs, 14);
    }

    #[test]
    fn retry_is_the_next_run() {
        let mut i = input(&[1, 2]);
        i.deferred = true;
        i.retry = true;
        let got = account_runs(&i);
        assert_eq!(
            (got.retry_runs, got.projected_probe_runs, got.total_runs),
            (1, 0, 2)
        );
    }
}
