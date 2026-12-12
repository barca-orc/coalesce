//! Pure assembly of engine attribution payloads from **already-fetched** inputs.

use coalesce_attribution::{incorporate_log_odds, CulpritBelief, CulpritSupport, LogOddsEvidence};
use coalesce_blame::{log_odds_from_signals, LogEvidenceConfig};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::ci_log::RawCiLog;

/// Everything the merge-queue already knows before calling attribution math.
#[derive(Clone, Debug)]
pub struct FailureAttributionInput {
    pub suspect_prs: Vec<u64>,
    pub file_owner: BTreeMap<PathBuf, u64>,
    /// PRs implicated by static import closure (from `coalesce-blame`).
    pub import_implicated: Vec<u64>,
    pub ci_log: RawCiLog,
    #[allow(clippy::struct_field_names)]
    pub log_evidence_config: LogEvidenceConfig,
}

#[derive(Clone, Debug)]
pub struct FailureAttributionBundle {
    /// Posterior after applying log-odds evidence (safe to pass as `culprit_belief` on `BatchCiFailed`).
    pub belief: CulpritBelief,
    /// Raw deltas (engine can re-apply or audit).
    pub failure_evidence: LogOddsEvidence,
}

/// Log-odds update + normalize; no network, no VCS.
pub fn build_failure_attribution(input: &FailureAttributionInput) -> FailureAttributionBundle {
    let evidence = log_odds_from_signals(
        &input.import_implicated,
        &input.ci_log.text,
        &input.file_owner,
        &input.log_evidence_config,
    );
    let order =
        coalesce_blame::probe_order_from_imports(&input.suspect_prs, &input.import_implicated);
    let prior = CulpritBelief::uniform(&order, CulpritSupport::Solo);
    let posterior = incorporate_log_odds(&prior, &evidence);
    FailureAttributionBundle {
        belief: posterior,
        failure_evidence: evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_implicated_puts_suspect_first_in_probe_order() {
        let input = FailureAttributionInput {
            suspect_prs: vec![1, 2, 3, 4],
            file_owner: BTreeMap::new(),
            import_implicated: vec![3],
            ci_log: RawCiLog::default(),
            log_evidence_config: LogEvidenceConfig::default(),
        };
        let bundle = build_failure_attribution(&input);
        assert_eq!(bundle.belief.order.first().copied(), Some(3));
    }
}
