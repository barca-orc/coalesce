//! Step-by-step views of belief updates (for tests and documentation).

use crate::belief::{CulpritBelief, CulpritSupport};
use crate::evidence::LogOddsEvidence;
use crate::update::{incorporate_log_odds, observe_probe_fail, observe_probe_pass};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeliefSnapshot {
    pub label: String,
    pub order: Vec<u64>,
    pub scores: Vec<f64>,
}

impl From<&CulpritBelief> for BeliefSnapshot {
    fn from(b: &CulpritBelief) -> Self {
        Self {
            label: String::new(),
            order: b.order.clone(),
            scores: b.scores.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityUpdateTrace {
    pub steps: Vec<BeliefSnapshot>,
}

impl ProbabilityUpdateTrace {
    pub fn push(&mut self, label: impl Into<String>, belief: &CulpritBelief) {
        let mut snap = BeliefSnapshot::from(belief);
        snap.label = label.into();
        self.steps.push(snap);
    }
}

/// Replay import evidence + optional probes; returns labeled score vectors.
pub fn trace_solo_batch_attribution(
    suspects: &[u64],
    evidence: &LogOddsEvidence,
    probe_pass: Option<&[u64]>,
    probe_fail: Option<&[u64]>,
) -> ProbabilityUpdateTrace {
    let mut trace = ProbabilityUpdateTrace { steps: Vec::new() };
    let mut belief = CulpritBelief::uniform(suspects, CulpritSupport::Solo);
    trace.push("uniform_prior", &belief);
    belief = incorporate_log_odds(&belief, evidence);
    trace.push("after_log_odds_evidence", &belief);
    if let Some(p) = probe_pass {
        belief = observe_probe_pass(&belief, p);
        trace.push("after_probe_pass", &belief);
    }
    if let Some(p) = probe_fail {
        belief = observe_probe_fail(&belief, p);
        trace.push("after_probe_fail", &belief);
    }
    trace
}

/// Documented walk-through matching case `01-signature-change` (PRs 101–103).
pub fn example_case_01_signature_change() -> ProbabilityUpdateTrace {
    let evidence = LogOddsEvidence {
        deltas: vec![(101, 2.0_f64.ln()), (102, 2.0_f64.ln())],
    };
    trace_solo_batch_attribution(&[101, 102, 103], &evidence, Some(&[103]), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_01_scores_match_manual_math() {
        let trace = example_case_01_signature_change();
        let after_ev = trace
            .steps
            .iter()
            .find(|s| s.label == "after_log_odds_evidence")
            .unwrap();
        assert!((after_ev.score(101) - 0.4).abs() < 1e-6);
        assert!((after_ev.score(102) - 0.4).abs() < 1e-6);
        assert!((after_ev.score(103) - 0.2).abs() < 1e-6);

        let after_pass = trace
            .steps
            .iter()
            .find(|s| s.label == "after_probe_pass")
            .unwrap();
        assert!((after_pass.score(103) - 0.0).abs() < 1e-9);
        assert!((after_pass.score(101) - 0.5).abs() < 1e-6);
        assert!((after_pass.score(102) - 0.5).abs() < 1e-6);
    }

    impl BeliefSnapshot {
        fn score(&self, pr: u64) -> f64 {
            self.order
                .iter()
                .position(|&id| id == pr)
                .map(|i| self.scores[i])
                .unwrap_or(0.0)
        }
    }
}
