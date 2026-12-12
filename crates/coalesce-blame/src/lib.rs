//! Blame helpers for multi-PR batch failures (import-based evidence).

mod case;
mod decision;
mod failure_classifier;
mod materialize;
mod blame;
mod log_evidence;
mod probe_prior;

pub use blame::{blame_by_imports, BlameResult};
pub use case::{BatchBlameAnswer, BatchBlameCase};
pub use decision::{
    decide_batch_outcome, BatchOutcomeDecision, FailureAnalysis, FailureCauseTag,
};
pub use failure_classifier::{
    classify_failure, CiJobObservation, ClassifyFailureInput, FailureClass,
};
pub use log_evidence::{log_odds_from_signals, LogEvidenceConfig};
pub use probe_prior::{
    belief_from_import_implication, first_probe_prs, probe_order_from_imports,
};
pub use materialize::{file_to_pr_map, materialize_batch_tree};