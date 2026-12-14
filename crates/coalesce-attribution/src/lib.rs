//! Score-based failure attribution: parser/effects supply evidence; the engine
//! applies pure Bayesian updates and chooses the next probe or eviction.

mod belief;
mod evidence;
mod explain;
mod plan;
mod update;

pub use belief::{CulpritBelief, CulpritSupport};
pub use evidence::LogOddsEvidence;
pub use explain::{
    example_case_01_signature_change, trace_solo_batch_attribution, BeliefSnapshot,
    ProbabilityUpdateTrace,
};
pub use plan::{
    mass_aware_split, plan_from_belief, AttributionAction, AttributionConfig, PlanContext,
};
pub use update::{halving_fallback, incorporate_log_odds, observe_probe_fail, observe_probe_pass};
