//! Merge-queue **engine**: pure domain logic with no platform or network I/O.
//!
//! Host integrations (GitHub, Depot, etc.) live in [`coalesce-effects`]. Language
//! parsers that build test dependency graphs live in `coalesce-parser-*` crates.
//! The runner wires ports into [`Engine::step`].

mod adapter_contract;
mod attribution;
mod bisect;
mod deps;
mod error;
mod event;
mod ids;
mod machine;
mod queue;
mod state;

/// Property-test simulator (A14 land gating, core + extended event profiles).
pub mod fuzz_harness;
/// Checkpoint / land-ack host loop (tier B recovery).
pub mod host_runtime;
/// Host observable state → [`EngineEvent`] planner (cold start / stale snapshot).
pub mod reconcile;

pub use adapter_contract::{
    adapter_may_execute, AdapterApprovedCommand, AdapterContractViolation,
};
pub use bisect::{BisectPassKey, BisectSession, BisectState};
pub use coalesce_attribution::{CulpritBelief, CulpritSupport, LogOddsEvidence};
pub use error::EngineError;
pub use event::EngineEvent;
pub use ids::{BatchId, PullRequestId, Revision};
pub use machine::{
    bisect_split, resolve_batch_failure, BatchFailureAction, BatchFailurePolicy, BatchState,
    CiFailureKind, ItemState, Transition,
};
pub use queue::{Batch, BatchStatus, QueueItem, QueueItemStatus};
pub use reconcile::{
    apply_reconcile_plan, reconcile_to_events, HostArmedPullRequest, HostBatchRun,
    HostReconcileView, HostSuiteState, ReconcilePlan,
};
pub use state::{Engine, EngineCommand, EngineConfig, EngineSnapshot, StepResult};
