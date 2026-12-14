//! Blame helpers for multi-PR batch failures (import-based evidence).

mod blame;
mod case;
mod decision;
mod evidence;
mod failure_classifier;
mod failure_paths;
mod graph_rank;
mod job_observation;
mod log_blame;
mod log_evidence;
mod materialize;
mod path_literals;
mod probe_prior;
mod replay_outcome;
mod test_id;

pub use blame::{apply_log_to_blame_ranks, blame_by_imports, BlameResult};
pub use case::{
    BatchBlameAnswer, BatchBlameCase, FileChange, MaterializeSpec, ObservedFailures,
    PullRequestMeta, TargetResult,
};
pub use decision::{
    decide_batch_outcome, sanitize_batch_outcome, BatchOutcomeDecision, FailureAnalysis,
    FailureCauseTag,
};
pub use evidence::{analyze_batch_from_blame, analyze_failure_from_evidence};
pub use failure_classifier::{
    classify_failure, CiJobObservation, ClassifyFailureInput, FailureClass,
};
pub use failure_paths::{
    file_index_for_case, normalize_failure_id, normalize_failure_ids, path_exists_in_index,
};
pub use graph_rank::{
    expected_halving_runs, expected_isolation_runs, is_unmodeled_change_path, PrRankDetail,
};
pub use job_observation::{
    merge_job_observations, merge_solo_from_job_records, JobObservationFile,
};
pub use log_blame::{log_implicated_prs, log_strong_prs, merge_log_blame};
pub use log_evidence::{log_odds_from_signals, LogEvidenceConfig};
pub use materialize::{
    base_fixture_files, file_change_from_patch, file_changes, file_to_pr_map,
    materialize_batch_tree, prepare_fixture_case,
};
pub use probe_prior::{belief_from_import_implication, first_probe_prs, probe_order_from_imports};
pub use replay_outcome::{analyses_from_blame, decide_with_replay_rules};
