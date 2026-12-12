use crate::ids::PullRequestId;
use crate::machine::CiFailureKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Key for a passing bisect probe (`catalog #43`).
pub type BisectPassKey = Vec<u64>;

pub fn bisect_pass_key(pull_requests: &[PullRequestId]) -> BisectPassKey {
    let mut ids: Vec<u64> = pull_requests.iter().map(|p| p.0).collect();
    ids.sort();
    ids
}

/// Tracks a multi-PR bisect until a culprit is found or n-way is proven (`catalog #37`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BisectSession {
    pub original_prs: Vec<PullRequestId>,
    pub reason: String,
    pub kind: CiFailureKind,
    /// Full combined batch was re-tested after all probes passed.
    pub full_retest_launched: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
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
    ) {
        self.session = Some(BisectSession {
            original_prs,
            reason,
            kind,
            full_retest_launched: false,
        });
    }

    pub fn clear_session(&mut self) {
        self.session = None;
    }
}