//! Import implication → culprit belief for engine bisect probe ordering.

use crate::log_evidence::{log_odds_from_signals, LogEvidenceConfig};
use coalesce_attribution::{
    incorporate_log_odds, plan_from_belief, AttributionAction, AttributionConfig, CulpritBelief,
    CulpritSupport, PlanContext,
};
use std::collections::{BTreeMap, BTreeSet};

/// Queue suspects with graph-reachable PRs first (stable), so bisect probes the
/// dependency neighborhood before unrelated batchmates. Reachability does not justify reject.
pub fn probe_order_from_imports(arming_order: &[u64], import_implicated: &[u64]) -> Vec<u64> {
    let implicated: BTreeSet<_> = import_implicated.iter().copied().collect();
    let mut ordered = Vec::with_capacity(arming_order.len());
    // `import_implicated` is graph rank order (highest score first).
    ordered.extend(
        import_implicated
            .iter()
            .copied()
            .filter(|p| arming_order.contains(p)),
    );
    ordered.extend(
        arming_order
            .iter()
            .copied()
            .filter(|p| !implicated.contains(p)),
    );
    ordered
}

/// Posterior for `BatchCiFailed { culprit_belief, .. }` from import closure only.
pub fn belief_from_import_implication(
    arming_order: &[u64],
    import_implicated: &[u64],
    config: &LogEvidenceConfig,
) -> CulpritBelief {
    let order = probe_order_from_imports(arming_order, import_implicated);
    let file_owner = BTreeMap::new();
    let evidence = log_odds_from_signals(import_implicated, "", &file_owner, config);
    let prior = CulpritBelief::uniform(&order, CulpritSupport::Solo);
    incorporate_log_odds(&prior, &evidence)
}

pub fn first_probe_prs(
    belief: &CulpritBelief,
    reason: &str,
    config: &AttributionConfig,
) -> Vec<u64> {
    match plan_from_belief(
        belief,
        reason,
        config,
        PlanContext {
            support: belief.support,
        },
    ) {
        AttributionAction::Probe { probe, .. } => probe,
        AttributionAction::Evict(pairs) => pairs.into_iter().map(|(id, _)| id).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_implicated_gets_solo_probe() {
        let belief =
            belief_from_import_implication(&[301, 302], &[301], &LogEvidenceConfig::default());
        let probe = first_probe_prs(&belief, "ratchet", &AttributionConfig::default());
        assert_eq!(probe, vec![301]);
    }
}
