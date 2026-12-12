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
pub use failure_observation::{observed_from_depot_jobs, ObservedCiFailure};
pub use github::{GitHubArmedPullRequest, GitHubConfig, GitHubConnector};
pub use host_view::host_reconcile_view_from_github;
pub use memory::MemoryConnector;