//! CI runs and minutes a failure decision costs, for scoring replay corpora on cost.
//!
//! Counted from what the decision and the engine would start, never from an answer key: the
//! culprit's place is unknown, so probes are the engine's worst case (rank budget, then
//! halving, then the last suspect alone).

use serde::Serialize;
use std::collections::BTreeSet;

/// What the replay knows about one batch failure when it scores cost.
#[derive(Clone, Debug, Default)]
pub struct RunAccountingInput<'a> {
    /// PRs in the batch, in arming order.
    pub arming_order: &'a [u64],
    /// PRs with a recorded solo-on-tip run.
    pub solo_run_prs: BTreeSet<u64>,
    /// The decision asks for a batch retry.
    pub retry: bool,
    /// The decision neither rejects nor lands anyone yet.
    pub deferred: bool,
    /// PRs the graph keeps as suspects for any failing test.
    pub survivors: BTreeSet<u64>,
    /// Every failing test has a recorded target result.
    pub target_known: bool,
    /// Rank-ordered probes before the engine falls back to halving.
    pub ranked_probe_budget: u32,
    /// Wall-clock CI minutes for one run, when known.
    pub minutes_per_run: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RunAccounting {
    /// The failing batch run itself.
    pub batch_runs: u32,
    pub retry_runs: u32,
    /// Solo runs already in the evidence (multi-PR batches; a one-PR batch's solo is the batch).
    pub recorded_solo_runs: u32,
    /// Target runs a deferred decision still needs (unknown target, or the culprit's check).
    pub target_runs: u32,
    /// Probe runs a deferred multi-PR decision may still need, at most.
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

/// Runs spent and still needed for one decision.
///
/// A retry is its own next run. A deferred decision needs a target run when any failing test
/// has no target result, or when probes will reach a culprit (the engine checks the target
/// before evicting it), and it always needs at least one more run.
pub fn account_runs(input: &RunAccountingInput<'_>) -> RunAccounting {
    let multi_pr = input.arming_order.len() > 1;
    let recorded_solo_runs = if multi_pr {
        input.solo_run_prs.len() as u32
    } else {
        0
    };
    let (target_runs, projected_probe_runs) = if !input.deferred || input.retry {
        (0, 0)
    } else if multi_pr {
        let unprobed = input
            .survivors
            .iter()
            .filter(|pr| !input.solo_run_prs.contains(pr))
            .count() as u32;
        let probes = worst_case_probes(unprobed, input.ranked_probe_budget);
        let target = u32::from(!input.target_known || probes > 0);
        (target.max(u32::from(probes == 0)), probes)
    } else {
        (1, 0)
    };
    let retry_runs = u32::from(input.retry);
    let total_runs = 1 + retry_runs + recorded_solo_runs + target_runs + projected_probe_runs;
    RunAccounting {
        batch_runs: 1,
        retry_runs,
        recorded_solo_runs,
        target_runs,
        projected_probe_runs,
        total_runs,
        minutes: input.minutes_per_run.map(|m| m * f64::from(total_runs)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(arming: &[u64], survivors: &[u64]) -> RunAccountingInput<'static> {
        RunAccountingInput {
            arming_order: Box::leak(arming.to_vec().into_boxed_slice()),
            survivors: survivors.iter().copied().collect(),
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
        let mut i = input(&[1, 2, 3], &[2]);
        i.solo_run_prs = BTreeSet::from([2]);
        i.minutes_per_run = Some(10.0);
        let got = account_runs(&i);
        assert_eq!((got.total_runs, got.minutes), (2, Some(20.0)));
    }

    #[test]
    fn deferred_multi_pr_counts_probes_and_the_target_run() {
        let mut i = input(&[1, 2, 3, 4], &[1, 2, 3, 4]);
        i.deferred = true;
        let got = account_runs(&i);
        assert_eq!(got.projected_probe_runs, 4);
        assert_eq!(got.target_runs, 1);
        assert_eq!(got.total_runs, 6);
    }

    #[test]
    fn deferred_with_every_survivor_probed_needs_only_the_target() {
        let mut i = input(&[1, 2], &[1]);
        i.deferred = true;
        i.solo_run_prs = BTreeSet::from([1, 2]);
        let got = account_runs(&i);
        assert_eq!((got.projected_probe_runs, got.target_runs), (0, 1));
    }

    #[test]
    fn deferred_one_pr_batch_needs_a_target_run() {
        let mut i = input(&[7], &[7]);
        i.deferred = true;
        assert_eq!(account_runs(&i).total_runs, 2);
    }

    #[test]
    fn retry_is_the_next_run() {
        let mut i = input(&[1, 2], &[1, 2]);
        i.deferred = true;
        i.retry = true;
        let got = account_runs(&i);
        assert_eq!(
            (got.retry_runs, got.projected_probe_runs, got.total_runs),
            (1, 0, 2)
        );
    }
}
