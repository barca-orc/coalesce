//! Concrete host integrations behind [`coalesce_effects`] ports.
//!
//! Pure merge-queue, blame, and parser logic never depends on this crate — only the runner
//! (or your service binary) wires connectors into a [`coalesce_effects::CommandDispatcher`].

pub mod depot;
pub mod failure_observation;
pub mod github;
pub mod host_view;
pub mod memory;

pub use depot::{DepotConfig, DepotConnector, JobStatus};
pub use failure_observation::{
    observed_from_depot_jobs, observed_with_retry_pass, ObservedCiFailure,
};
pub use github::{
    GitHubArmedPullRequest, GitHubConfig, GitHubConnector, ObserveBatchRefMode, TipCheckOutcome,
};
pub use host_view::{
    ci_run_hints_from_journal_lines, ci_run_id_from_depot_host, ci_run_id_from_host,
    depot_batch_runs_for_snapshot, depot_run_id_for_batch, host_reconcile_view_from_github,
    host_reconcile_view_with_depot, host_reconcile_view_with_github_actions, CiRunJournalHint,
};
pub use memory::MemoryConnector;
