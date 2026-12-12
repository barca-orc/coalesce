//! Library surface for integration tests and embedders.

pub mod adapter_gate;
pub mod command_exec;
pub mod depot_smoke;
pub mod decision_apply;
pub mod failure_attribution;
pub mod failure_case;
pub mod failure_observe;
pub mod failure_pipeline;
pub mod failure_replay;
pub mod parser_registry;
pub mod host_sync;
pub mod replay;
pub mod run_loop;
pub mod run_budget;
pub mod write_mode;
mod host_ci;
pub use host_ci::HostCi;
pub mod state_store;
