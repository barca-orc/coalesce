use crate::belief::{CulpritBelief, CulpritSupport};
use crate::evidence::LogOddsEvidence;

/// Multiply each named suspect's odds by `exp(delta)`, then renormalize.
pub fn incorporate_log_odds(belief: &CulpritBelief, evidence: &LogOddsEvidence) -> CulpritBelief {
    let mut next = belief.clone();
    for (pr, delta) in &evidence.deltas {
        if let Some(i) = next.index(*pr) {
            next.scores[i] *= delta.exp();
        }
    }
    next.renormalize();
    next
}

/// Uniform belief over the suspects not yet cleared: plain halving from here on.
pub fn halving_fallback(belief: &CulpritBelief) -> CulpritBelief {
    let remaining: Vec<u64> = belief
        .order
        .iter()
        .copied()
        .filter(|id| belief.score(*id) > f64::EPSILON)
        .collect();
    let suspects = if remaining.is_empty() {
        &belief.order
    } else {
        &remaining
    };
    CulpritBelief::uniform(suspects, belief.support)
}

/// Probe subset passed CI: guilty party is outside the probe (solo support).
pub fn observe_probe_pass(belief: &CulpritBelief, probe: &[u64]) -> CulpritBelief {
    let probe_set: std::collections::BTreeSet<_> = probe.iter().copied().collect();
    let mut next = belief.clone();
    match belief.support {
        CulpritSupport::Solo | CulpritSupport::Unknown => {
            for (id, score) in next.order.iter().zip(next.scores.iter_mut()) {
                if probe_set.contains(id) {
                    *score = 0.0;
                }
            }
        }
        CulpritSupport::Interaction | CulpritSupport::NWay => {
            let shrink = 0.35_f64;
            for (id, score) in next.order.iter().zip(next.scores.iter_mut()) {
                if probe_set.contains(id) {
                    *score *= shrink;
                }
            }
        }
    }
    next.renormalize();
    next
}

/// Probe subset failed CI: concentrate mass on probe members (solo support).
pub fn observe_probe_fail(belief: &CulpritBelief, probe: &[u64]) -> CulpritBelief {
    let probe_set: std::collections::BTreeSet<_> = probe.iter().copied().collect();
    let mut next = belief.clone();
    match belief.support {
        CulpritSupport::Solo | CulpritSupport::Unknown => {
            if probe.len() == 1 {
                next.scores.fill(0.0);
                if let Some(i) = next.index(probe[0]) {
                    next.scores[i] = 1.0;
                }
            } else {
                let sum_in_probe: f64 = next
                    .order
                    .iter()
                    .zip(next.scores.iter())
                    .filter(|(id, _)| probe_set.contains(id))
                    .map(|(_, s)| *s)
                    .sum();
                for (id, score) in next.order.iter().zip(next.scores.iter_mut()) {
                    if probe_set.contains(id) {
                        *score = if sum_in_probe > f64::EPSILON {
                            *score / sum_in_probe
                        } else {
                            1.0 / probe.len() as f64
                        };
                    } else {
                        *score = 0.0;
                    }
                }
            }
        }
        CulpritSupport::Interaction | CulpritSupport::NWay => {
            let boost = 2.0_f64;
            for (id, score) in next.order.iter().zip(next.scores.iter_mut()) {
                if probe_set.contains(id) {
                    *score *= boost;
                }
            }
        }
    }
    next.renormalize();
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_odds_skews_toward_named_pr() {
        let prior = CulpritBelief::uniform(&[1, 2, 3], CulpritSupport::Solo);
        let evidence = LogOddsEvidence {
            deltas: vec![(2, 2.0)],
        };
        let post = incorporate_log_odds(&prior, &evidence);
        assert!(post.score(2) > post.score(1));
    }

    #[test]
    fn solo_probe_pass_zeros_probe_mass() {
        let prior = CulpritBelief::uniform(&[1, 2, 3, 4], CulpritSupport::Solo);
        let post = observe_probe_pass(&prior, &[1, 2]);
        assert_eq!(post.score(1), 0.0);
        assert!(post.score(3) > 0.4);
    }
}

#[cfg(test)]
mod halving_tests {
    use super::*;

    #[test]
    fn fallback_is_uniform_over_uncleared_suspects() {
        let b =
            CulpritBelief::with_scores(&[1, 2, 3, 4], &[0.0, 0.7, 0.2, 0.1], CulpritSupport::Solo);
        let h = halving_fallback(&b);
        assert_eq!(h.order, vec![2, 3, 4]);
        assert!(h.is_uniform());
    }
}
