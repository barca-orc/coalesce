use crate::ids::{BatchId, PullRequestId};
use crate::machine::CiFailureKind;
use coalesce_attribution::CulpritBelief;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

/// Key for a passing bisect probe (`catalog #43`).
pub type BisectPassKey = Vec<u64>;

pub fn bisect_pass_key(pull_requests: &[PullRequestId]) -> BisectPassKey {
    let mut ids: Vec<u64> = pull_requests.iter().map(|p| p.0).collect();
    ids.sort();
    ids
}

/// Pair probes after the full group failed again while all smaller probes passed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractionInvestigation {
    pub pairs: VecDeque<[PullRequestId; 2]>,
    pub active: Option<BatchId>,
}

/// Tracks a multi-PR bisect until a culprit is found or n-way is proven (`catalog #37`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BisectSession {
    pub original_prs: Vec<PullRequestId>,
    pub reason: String,
    pub kind: CiFailureKind,
    /// Full combined batch was re-tested after all probes passed.
    pub full_retest_launched: bool,
    #[serde(default)]
    pub interaction: Option<InteractionInvestigation>,
    /// Posterior culprit belief updated as probes pass or fail.
    pub belief: CulpritBelief,
    /// When true, non-uniform prior — replan probes after passes; when false, classic defer queue.
    pub score_driven: bool,
    /// Rank-ordered replans so far; past the configured budget the session halves instead.
    #[serde(default)]
    pub ranked_probes: u32,
    /// Initial graph scores are retained for ranking pair probes after solo evidence changes.
    #[serde(default)]
    pub pair_probe_scores: Vec<(u64, f64)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BisectState {
    pub session: Option<BisectSession>,
    pub pass_cache: BTreeSet<BisectPassKey>,
}

impl BisectState {
    pub fn record_pass(&mut self, pull_requests: &[PullRequestId]) {
        self.pass_cache.insert(bisect_pass_key(pull_requests));
    }

    pub fn has_cached_pass(&self, pull_requests: &[PullRequestId]) -> bool {
        self.pass_cache.contains(&bisect_pass_key(pull_requests))
    }

    pub fn start_session(
        &mut self,
        original_prs: Vec<PullRequestId>,
        reason: String,
        kind: CiFailureKind,
        belief: CulpritBelief,
    ) {
        let score_driven = !belief.is_uniform();
        let pair_probe_scores = belief
            .order
            .iter()
            .copied()
            .zip(belief.scores.iter().copied())
            .collect();
        self.session = Some(BisectSession {
            original_prs,
            reason,
            kind,
            full_retest_launched: false,
            interaction: None,
            belief,
            score_driven,
            ranked_probes: 0,
            pair_probe_scores,
        });
    }

    pub fn clear_session(&mut self) {
        self.session = None;
    }
}
