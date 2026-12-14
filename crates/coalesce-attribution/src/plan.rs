use crate::belief::{CulpritBelief, CulpritSupport};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttributionConfig {
    /// Evict immediately when any suspect's posterior mass reaches this threshold.
    pub evict_threshold: f64,
    /// When top score ≥ second × margin, prefer a singleton probe over a mass split.
    pub solo_probe_margin: f64,
    /// Rank-ordered probes per bisect session before falling back to plain halving, so a
    /// misleading prior costs at most this many extra runs.
    pub max_ranked_probes: u32,
}

impl Default for AttributionConfig {
    fn default() -> Self {
        Self {
            evict_threshold: 0.85,
            solo_probe_margin: 1.75,
            max_ranked_probes: 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanContext {
    pub support: CulpritSupport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttributionAction {
    Evict(Vec<(u64, String)>),
    Probe {
        probe: Vec<u64>,
        defer: Vec<Vec<u64>>,
    },
}

/// Split ordered suspects: uniform beliefs use index bisect; skewed beliefs use ≥½ mass prefix.
pub fn mass_aware_split(order: &[u64], belief: &CulpritBelief) -> (Vec<u64>, Vec<u64>) {
    if order.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if belief.is_uniform() || order.len() == 1 {
        let mid = order.len() / 2;
        if mid == 0 {
            return (order.to_vec(), Vec::new());
        }
        return (order[..mid].to_vec(), order[mid..].to_vec());
    }

    let total: f64 = order.iter().map(|id| belief.score(*id)).sum();
    let target = total * 0.5;
    let mut cumulative = 0.0_f64;
    let mut split_at = order.len();
    for (i, id) in order.iter().enumerate() {
        cumulative += belief.score(*id);
        if cumulative >= target && i + 1 < order.len() {
            split_at = i + 1;
            break;
        }
    }
    if split_at == 0 {
        split_at = 1;
    }
    (order[..split_at].to_vec(), order[split_at..].to_vec())
}

fn top_two_scores(belief: &CulpritBelief) -> (f64, f64) {
    let mut sorted: Vec<f64> = belief.scores.to_vec();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let top = sorted.first().copied().unwrap_or(0.0);
    let second = sorted.get(1).copied().unwrap_or(0.0);
    (top, second)
}

/// Choose the next eviction or bisect probe from a posterior over suspects.
pub fn plan_from_belief(
    belief: &CulpritBelief,
    reason: &str,
    config: &AttributionConfig,
    ctx: PlanContext,
) -> AttributionAction {
    if belief.order.is_empty() {
        return AttributionAction::Evict(Vec::new());
    }

    if matches!(ctx.support, CulpritSupport::NWay) {
        return AttributionAction::Evict(
            belief
                .order
                .iter()
                .map(|id| (*id, format!("n-way interaction suspected; {reason}")))
                .collect(),
        );
    }

    // The last suspect left by elimination has not failed alone yet: run it alone. A failed
    // one-PR run is resolved by the engine (target run, then evict), never here.
    if belief.order.len() == 1 {
        return AttributionAction::Probe {
            probe: vec![belief.order[0]],
            defer: Vec::new(),
        };
    }

    // A prior or posterior mass is never enough to evict a PR from a multi-PR set: probe the
    // top suspect alone, and evict only when that solo probe fails (the `len() == 1` case).
    if let Some(id) = belief.argmax() {
        if belief.score(id) >= config.evict_threshold {
            let rest: Vec<u64> = belief.order.iter().copied().filter(|p| *p != id).collect();
            return AttributionAction::Probe {
                probe: vec![id],
                defer: if rest.is_empty() {
                    Vec::new()
                } else {
                    vec![rest]
                },
            };
        }
    }

    let active: Vec<u64> = belief
        .order
        .iter()
        .copied()
        .filter(|id| belief.score(*id) > f64::EPSILON)
        .collect();

    let work = if active.len() >= 2 {
        &active
    } else {
        &belief.order
    };

    let (top, second) = top_two_scores(belief);
    if work.len() > 1 && top >= second * config.solo_probe_margin {
        if let Some(id) = belief.argmax() {
            let rest: Vec<u64> = work.iter().copied().filter(|p| *p != id).collect();
            let defer = if rest.is_empty() {
                Vec::new()
            } else {
                vec![rest]
            };
            return AttributionAction::Probe {
                probe: vec![id],
                defer,
            };
        }
    }

    let restricted = CulpritBelief {
        order: work.to_vec(),
        scores: work.iter().map(|id| belief.score(*id)).collect(),
        support: belief.support,
    };
    let (probe, right) = mass_aware_split(work, &restricted);
    let defer = if right.is_empty() {
        Vec::new()
    } else {
        vec![right]
    };
    AttributionAction::Probe { probe, defer }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::belief::CulpritSupport;

    #[test]
    fn uniform_four_way_matches_binary_bisect_indices() {
        let belief = CulpritBelief::uniform(&[1, 2, 3, 4], CulpritSupport::Solo);
        let (probe, right) = mass_aware_split(&belief.order, &belief);
        assert_eq!(probe, vec![1, 2]);
        assert_eq!(right, vec![3, 4]);
    }

    #[test]
    fn skewed_belief_probes_high_score_suspect_first() {
        let belief = CulpritBelief::with_scores(
            &[1, 2, 3, 4],
            &[0.05, 0.05, 0.75, 0.15],
            CulpritSupport::Solo,
        );
        let action = plan_from_belief(
            &belief,
            "red",
            &AttributionConfig {
                evict_threshold: 0.9,
                ..AttributionConfig::default()
            },
            PlanContext {
                support: CulpritSupport::Solo,
            },
        );
        match action {
            AttributionAction::Probe { probe, .. } => assert_eq!(probe, vec![3]),
            other => panic!("expected singleton probe, got {other:?}"),
        }
    }

    #[test]
    fn high_confidence_probes_alone_instead_of_evicting() {
        let belief =
            CulpritBelief::with_scores(&[1, 2, 3], &[0.02, 0.03, 0.95], CulpritSupport::Solo);
        let action = plan_from_belief(
            &belief,
            "red",
            &AttributionConfig::default(),
            PlanContext {
                support: CulpritSupport::Solo,
            },
        );
        assert_eq!(
            action,
            AttributionAction::Probe {
                probe: vec![3],
                defer: vec![vec![1, 2]],
            }
        );
    }
}
