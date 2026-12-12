//! Blame helpers for multi-PR batch failures (import-based evidence).

mod case;
mod materialize;
mod blame;
mod log_evidence;

pub use blame::{blame_by_imports, BlameResult};
pub use case::{BatchBlameAnswer, BatchBlameCase};
pub use log_evidence::{log_odds_from_signals, LogEvidenceConfig};
pub use materialize::{file_to_pr_map, materialize_batch_tree};