//! Merge-queue **engine**: pure domain logic with no platform or network I/O.
//!
//! Host integrations (GitHub, Depot, etc.) live in [`coalesce-effects`]. Language
//! parsers that build test dependency graphs live in `coalesce-parser-*` crates.
//! The runner wires ports into [`Engine::step`].

mod error;
mod event;
mod ids;
mod machine;
mod queue;
mod state;

pub use error::EngineError;
pub use event::EngineEvent;
pub use ids::{BatchId, PullRequestId, Revision};
pub use machine::{
    resolve_batch_failure, BatchFailurePolicy, BatchFailureResolution, BatchState, CiFailureKind,
    ItemState, Transition,
};
pub use queue::{Batch, BatchStatus, QueueItem, QueueItemStatus};
pub use state::{Engine, EngineCommand, EngineConfig, EngineSnapshot, StepResult};
