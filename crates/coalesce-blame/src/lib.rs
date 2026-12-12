//! Blame helpers for multi-PR batch failures (import-based evidence).

mod blame;
mod case;
mod decision;
mod evidence;
mod failure_classifier;
mod log_evidence;
mod materialize;
mod probe_prior;

pub use blame::{blame_by_imports, BlameResult};
pub use case::{BatchBlameAnswer, BatchBlameCase, ObservedFailures, PullRequestMeta};
pub use decision::{decide_batch_outcome, BatchOutcomeDecision, FailureAnalysis, FailureCauseTag};
pub use evidence::{analyze_batch_from_blame, analyze_failure_from_evidence};
pub use failure_classifier::{
    classify_failure, CiJobObservation, ClassifyFailureInput, FailureClass,
};
pub use log_evidence::{log_odds_from_signals, LogEvidenceConfig};
pub use materialize::{file_to_pr_map, materialize_batch_tree};
pub use probe_prior::{belief_from_import_implication, first_probe_prs, probe_order_from_imports};
