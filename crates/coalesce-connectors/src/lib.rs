//! Concrete host integrations behind [`coalesce_effects`] ports.
//!
//! Pure merge-queue, blame, and parser logic never depends on this crate — only the runner
//! (or your service binary) wires connectors into a [`coalesce_effects::CommandDispatcher`].

pub mod depot;
pub mod github;
pub mod memory;

pub use depot::{DepotConfig, DepotConnector};
pub use github::{GitHubArmedPullRequest, GitHubConfig, GitHubConnector};
pub use memory::MemoryConnector;