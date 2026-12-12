//! One host tick: load state → reconcile → step → persist → failure pipeline on CI fail.

use crate::failure_pipeline::{run_failure_pipeline, FailurePipelineError};
use crate::state_store::{JournalLine, StateStore, StateStoreError};
use coalesce_blame::BatchOutcomeDecision;
use coalesce_engine::{reconcile_to_events, Engine, EngineConfig, EngineEvent};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RunLoopError {
    #[error("engine: {0}")]
    Engine(#[from] coalesce_engine::EngineError),
    #[error("state: {0}")]
    State(#[from] StateStoreError),
    #[error("failure pipeline: {0}")]
    Failure(#[from] FailurePipelineError),
}

#[derive(Debug)]
pub struct RunTickOutput {
    pub decisions: Vec<BatchOutcomeDecision>,
    pub command_count: usize,
}

pub struct RunOptions<'a> {
    pub dry_run: bool,
    pub failure_fixture: Option<&'a Path>,
}

/// Advance engine toward `host`, persist snapshot, journal reconcile + classify + decision.
pub fn run_tick(
    store: &StateStore,
    host: &coalesce_engine::reconcile::HostReconcileView,
    opts: &RunOptions<'_>,
) -> Result<RunTickOutput, RunLoopError> {
    let mut engine = Engine::new(EngineConfig::default());
    let prior = store.restore_engine(&mut engine)?;
    let plan = reconcile_to_events(prior.as_ref(), host);

    store.append_journal(&JournalLine {
        kind: "reconcile_plan".into(),
        detail: serde_json::json!({ "event_count": plan.events.len() }),
    })?;

    let mut decisions = Vec::new();
    let mut command_count = 0usize;

    for event in &plan.events {
        if let EngineEvent::BatchCiFailed { batch, reason, .. } = event {
            if let Some(fixture) = opts.failure_fixture {
                let pipeline = run_failure_pipeline(fixture)?;
                for c in &pipeline.classifications {
                    store.append_journal(&JournalLine {
                        kind: "failure_classified".into(),
                        detail: serde_json::json!({
                            "batch": batch.0,
                            "failed": c.failed,
                            "class": format!("{:?}", c.class),
                            "reason": reason,
                        }),
                    })?;
                }
                for (i, analysis) in pipeline.analyses.iter().enumerate() {
                    store.append_journal(&JournalLine {
                        kind: "failure_analyzed".into(),
                        detail: serde_json::json!({
                            "batch": batch.0,
                            "index": i,
                            "cause": format!("{:?}", analysis.cause),
                            "culprit_sets": analysis.culprit_sets,
                        }),
                    })?;
                }
                let decision = pipeline.decision;
                store.append_journal(&JournalLine {
                    kind: "batch_outcome_decision".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "reject": decision.reject,
                        "land": decision.land,
                        "retry": decision.retry,
                    }),
                })?;
                decisions.push(decision);
            }
        }
        let step = engine.step(event.clone())?;
        command_count += step.commands.len();
        if opts.dry_run {
            for cmd in &step.commands {
                store.append_journal(&JournalLine {
                    kind: "command_skipped_dry_run".into(),
                    detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
                })?;
            }
        }
    }

    let result_snapshot = engine.snapshot().clone();
    store.save_snapshot(&result_snapshot)?;
    store.append_journal(&JournalLine {
        kind: "snapshot_saved".into(),
        detail: serde_json::json!({ "queue_len": result_snapshot.queue.len() }),
    })?;

    Ok(RunTickOutput {
        decisions,
        command_count,
    })
}