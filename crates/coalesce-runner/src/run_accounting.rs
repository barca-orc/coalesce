//! CI runs and minutes a failure decision costs, for scoring replay corpora on cost.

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
    /// Graph survivors in probe order (highest rank first).
    pub suspect_order: &'a [u64],
    /// The PR the answer key blames, when there is one.
    pub breaker: Option<u64>,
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
    /// Solo probes a deferred decision still needs, in rank order, to reach the breaker.
    pub projected_probe_runs: u32,
    pub total_runs: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<f64>,
}

/// Runs spent and still needed for one decision.
///
/// A retry is its own next run. Otherwise every deferred decision needs at least one more run:
/// a one-PR batch runs the target; a multi-PR batch probes PRs without a solo run in rank
/// order, stopping at a known breaker. A breaker missing from the order (graph-eliminated)
/// costs every unprobed PR; with no breaker, every unprobed survivor.
pub fn account_runs(input: &RunAccountingInput<'_>) -> RunAccounting {
    let multi_pr = input.arming_order.len() > 1;
    let recorded_solo_runs = if multi_pr {
        input.solo_run_prs.len() as u32
    } else {
        0
    };
    let unprobed = |prs: &[u64]| -> Vec<u64> {
        prs.iter()
            .copied()
            .filter(|pr| !(multi_pr && input.solo_run_prs.contains(pr)))
            .collect()
    };
    let projected_probe_runs = if !input.deferred || input.retry {
        0
    } else if !multi_pr {
        1
    } else {
        let order = unprobed(input.suspect_order);
        match input.breaker {
            Some(b) if input.solo_run_prs.contains(&b) => 0,
            Some(b) => match order.iter().position(|pr| *pr == b) {
                Some(i) => i as u32 + 1,
                None => unprobed(input.arming_order).len() as u32,
            },
            None => order.len() as u32,
        }
        .max(1)
    };
    let retry_runs = u32::from(input.retry);
    let total_runs = 1 + retry_runs + recorded_solo_runs + projected_probe_runs;
    RunAccounting {
        batch_runs: 1,
        retry_runs,
        recorded_solo_runs,
        projected_probe_runs,
        total_runs,
        minutes: input.minutes_per_run.map(|m| m * f64::from(total_runs)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(arming: &'a [u64], order: &'a [u64]) -> RunAccountingInput<'a> {
        RunAccountingInput {
            arming_order: arming,
            suspect_order: order,
            ..Default::default()
        }
    }

    #[test]
    fn reject_on_recorded_solo_costs_batch_plus_solo() {
        let mut i = input(&[1, 2, 3], &[2, 1]);
        i.solo_run_prs = BTreeSet::from([2]);
        i.breaker = Some(2);
        i.minutes_per_run = Some(10.0);
        let got = account_runs(&i);
        assert_eq!(got.total_runs, 2);
        assert_eq!(got.projected_probe_runs, 0);
        assert_eq!(got.minutes, Some(20.0));
    }

    #[test]
    fn defer_probes_in_rank_order_until_breaker() {
        let mut i = input(&[1, 2, 3, 4], &[4, 3, 1]);
        i.deferred = true;
        i.breaker = Some(1);
        assert_eq!(account_runs(&i).projected_probe_runs, 3);
        assert_eq!(account_runs(&i).total_runs, 4);
    }

    #[test]
    fn eliminated_breaker_costs_every_unprobed_pr() {
        let mut i = input(&[1, 2, 3, 4], &[4, 3]);
        i.deferred = true;
        i.breaker = Some(1);
        i.solo_run_prs = BTreeSet::from([4]);
        let got = account_runs(&i);
        assert_eq!(got.recorded_solo_runs, 1);
        assert_eq!(got.projected_probe_runs, 3);
    }

    #[test]
    fn retry_without_breaker_needs_no_probes() {
        let mut i = input(&[1, 2], &[1, 2]);
        i.deferred = true;
        i.retry = true;
        let got = account_runs(&i);
        assert_eq!(
            (got.retry_runs, got.projected_probe_runs, got.total_runs),
            (1, 0, 2)
        );
    }

    #[test]
    fn deferred_one_pr_batch_needs_a_target_run() {
        let mut i = input(&[7], &[7]);
        i.solo_run_prs = BTreeSet::from([7]);
        i.deferred = true;
        i.breaker = Some(7);
        let got = account_runs(&i);
        assert_eq!((got.recorded_solo_runs, got.total_runs), (0, 2));
    }

    #[test]
    fn deferred_with_breaker_already_probed_still_needs_a_run() {
        let mut i = input(&[1, 2], &[1, 2]);
        i.solo_run_prs = BTreeSet::from([1]);
        i.deferred = true;
        i.breaker = Some(1);
        assert_eq!(account_runs(&i).projected_probe_runs, 1);
    }

    #[test]
    fn decided_one_pr_batch_costs_only_the_batch() {
        let i = input(&[7], &[7]);
        assert_eq!(account_runs(&i).total_runs, 1);
    }
}
