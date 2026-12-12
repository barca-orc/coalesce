//! Execute [`EngineCommand`]s via [`CommandDispatcher`] and feed resulting events back into the engine.

use crate::adapter_gate::{defer_speculative_tree_if_needed, try_release_deferred};
use crate::failure_case::blame_case_for_batch;
use crate::failure_pipeline::{
    journal_failure_pipeline, run_failure_pipeline, run_failure_pipeline_on_case,
};
use crate::run_loop::RunOptions;
use crate::state_store::{JournalLine, StateStore};
use coalesce_connectors::{DepotConnector, GitHubConnector, MemoryConnector};
use coalesce_effects::{CiLogPort, CiPort, CiRunId, CommandDispatcher, EffectsError};
use coalesce_engine::{Engine, EngineCommand, EngineEvent};
use std::collections::VecDeque;
use thiserror::Error;

pub type HostDispatcher =
    CommandDispatcher<GitHubConnector, DepotConnector, GitHubConnector>;

#[derive(Debug, Error)]
pub enum CommandExecError {
    #[error("engine: {0}")]
    Engine(#[from] coalesce_engine::EngineError),
    #[error("effects: {0}")]
    Effects(#[from] EffectsError),
    #[error("state: {0}")]
    State(#[from] crate::state_store::StateStoreError),
    #[error("failure pipeline: {0}")]
    Failure(#[from] crate::failure_pipeline::FailurePipelineError),
}

fn journal_command(
    store: &StateStore,
    kind: &str,
    cmd: &EngineCommand,
) -> Result<(), CommandExecError> {
    store.append_journal(&JournalLine {
        kind: kind.into(),
        detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
    })?;
    Ok(())
}

async fn maybe_analyze_depot_failure(
    store: &StateStore,
    github: &GitHubConnector,
    depot: &DepotConnector,
    engine: &Engine,
    run: &CiRunId,
    batch: coalesce_engine::BatchId,
    reason: &str,
    opts: &RunOptions<'_>,
) -> Result<Option<crate::failure_pipeline::FailurePipelineResult>, CommandExecError> {
    use coalesce_connectors::observed_from_depot_jobs;

    let jobs = depot.per_job_results(run).await?;
    let log_text = depot
        .fetch_run_log(run)
        .await
        .map(|l| l.text)
        .unwrap_or_default();
    let observed = observed_from_depot_jobs(&jobs, &log_text);
    store.append_journal(&JournalLine {
        kind: "failure_observed".into(),
        detail: serde_json::json!({
            "batch": batch.0,
            "run": run.0,
            "batch_failed": observed.batch_failed,
        }),
    })?;

    if let Some(workspace) = opts.failure_workspace {
        let case = blame_case_for_batch(github, engine.snapshot(), batch, &observed).await?;
        let pipeline = run_failure_pipeline_on_case(workspace, case)?;
        journal_failure_pipeline(store, batch, &pipeline, reason)?;
        return Ok(Some(pipeline));
    }
    if let Some(fixture) = opts.failure_fixture {
        let pipeline = run_failure_pipeline(fixture)?;
        journal_failure_pipeline(store, batch, &pipeline, reason)?;
        return Ok(Some(pipeline));
    }
    Ok(None)
}

/// Run `RunCi` through Depot so we can journal the run id for log/blame follow-up.
async fn dispatch_run_ci(
    store: &StateStore,
    github: &GitHubConnector,
    depot: &DepotConnector,
    engine: &Engine,
    batch: coalesce_engine::BatchId,
    revision: coalesce_engine::Revision,
    opts: &RunOptions<'_>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let run = CiPort::trigger_batch(depot, batch, revision).await?;
    store
        .append_journal(&JournalLine {
            kind: "ci_run_started".into(),
            detail: serde_json::json!({ "batch": batch.0, "run": run.0 }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    let status = CiPort::poll_until_complete(depot, &run).await?;
    let events = match status {
        coalesce_effects::CiStatus::Passed => vec![EngineEvent::BatchCiPassed { batch }],
        coalesce_effects::CiStatus::Failed { reason } => {
            vec![EngineEvent::BatchCiFailed {
                batch,
                reason: reason.clone(),
                kind: coalesce_engine::CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            }]
        }
        coalesce_effects::CiStatus::Cancelled { reason } => {
            vec![EngineEvent::BatchCiFailed {
                batch,
                reason: reason.clone(),
                kind: coalesce_engine::CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            }]
        }
        coalesce_effects::CiStatus::Transient { reason } => {
            vec![EngineEvent::BatchCiFailed {
                batch,
                reason: reason.clone(),
                kind: coalesce_engine::CiFailureKind::Transient,
                culprit_belief: None,
                failure_evidence: None,
            }]
        }
    };

    if events
        .first()
        .map(|e| matches!(e, EngineEvent::BatchCiFailed { .. }))
        .unwrap_or(false)
    {
        let reason = match &events[0] {
            EngineEvent::BatchCiFailed { reason, .. } => reason.as_str(),
            _ => "ci failed",
        };
        let _ = maybe_analyze_depot_failure(store, github, depot, engine, &run, batch, reason, opts)
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
    }

    Ok(events)
}

async fn dispatch_one(
    store: &StateStore,
    dispatcher: &HostDispatcher,
    github: &GitHubConnector,
    depot: &DepotConnector,
    engine: &Engine,
    opts: &RunOptions<'_>,
    cmd: EngineCommand,
) -> Result<Vec<EngineEvent>, EffectsError> {
    match cmd {
        EngineCommand::RunCi {
            batch,
            revision,
        } if !opts.dry_run => {
            dispatch_run_ci(store, github, depot, engine, batch, revision, opts).await
        }
        other => dispatcher.dispatch(other).await,
    }
}

/// After each reconcile `step`, drain emitted commands (start batch → CI → land).
pub async fn drain_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    dispatcher: &HostDispatcher,
    github: &GitHubConnector,
    depot: &DepotConnector,
    opts: &RunOptions<'_>,
    initial: Vec<EngineCommand>,
) -> Result<usize, CommandExecError> {
    let mut pending: VecDeque<EngineCommand> = initial.into();
    let mut deferred_tree: Option<EngineCommand> = None;
    let mut executed = 0usize;

    loop {
        if let Some(cmd) = try_release_deferred(&mut deferred_tree, engine) {
            pending.push_front(cmd);
        }
        let Some(cmd) = pending.pop_front() else {
            break;
        };
        if opts.dry_run {
            journal_command(store, "command_skipped_dry_run", &cmd)?;
            continue;
        }
        if defer_speculative_tree_if_needed(store, engine, &cmd)? {
            deferred_tree = Some(cmd);
            continue;
        }
        journal_command(store, "command_dispatched", &cmd)?;
        let events = dispatch_one(store, dispatcher, github, depot, engine, opts, cmd).await?;
        executed += 1;
        for event in events {
            if let EngineEvent::BatchCiFailed {
                batch, reason, ..
            } = &event
            {
                if opts.failure_workspace.is_none() {
                    if let Some(fixture) = opts.failure_fixture {
                        let pipeline = run_failure_pipeline(fixture)?;
                        journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                    }
                }
            }
            let step = engine.step(event)?;
            for next in step.commands {
                pending.push_back(next);
            }
        }
    }
    Ok(executed)
}

pub type MemoryDispatcher =
    CommandDispatcher<MemoryConnector, MemoryConnector, MemoryConnector>;

/// Memory ports for integration tests (shadow-run #14); uses generic dispatcher for all commands.
pub async fn drain_memory_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    memory: &MemoryConnector,
    opts: &RunOptions<'_>,
    initial: Vec<EngineCommand>,
) -> Result<usize, CommandExecError> {
    let dispatcher = CommandDispatcher::new(
        memory.clone(),
        memory.clone(),
        memory.clone(),
    );
    let mut pending: VecDeque<EngineCommand> = initial.into();
    let mut deferred_tree: Option<EngineCommand> = None;
    let mut executed = 0usize;

    loop {
        if let Some(cmd) = try_release_deferred(&mut deferred_tree, engine) {
            pending.push_front(cmd);
        }
        let Some(cmd) = pending.pop_front() else {
            break;
        };
        if opts.dry_run {
            journal_command(store, "command_skipped_dry_run", &cmd)?;
            continue;
        }
        if defer_speculative_tree_if_needed(store, engine, &cmd)? {
            deferred_tree = Some(cmd);
            continue;
        }
        if let EngineCommand::RunCi { batch, .. } = &cmd {
            store.append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({
                    "batch": batch.0,
                    "run": format!("memory-run-{}", batch.0),
                }),
            })?;
        }
        journal_command(store, "command_dispatched", &cmd)?;
        let events = dispatcher.dispatch(cmd).await?;
        executed += 1;
        for event in events {
            let step = engine.step(event)?;
            for next in step.commands {
                pending.push_back(next);
            }
        }
    }
    Ok(executed)
}