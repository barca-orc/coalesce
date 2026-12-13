//! Execute [`EngineCommand`]s via [`CommandDispatcher`] and feed resulting events back into the engine.

use crate::adapter_gate::{defer_speculative_tree_if_needed, try_release_deferred};
use crate::failure_attribution::{attribution_bundle_for_batch, merge_attribution_into_failed};
use crate::failure_case::blame_case_for_batch;
use crate::failure_pipeline::{
    journal_failure_pipeline, run_failure_pipeline, run_failure_pipeline_on_case,
};
use crate::host_ci::HostCi;
use crate::host_sync::tip_failed_tests_from_store;
use crate::run_loop::RunOptions;
use crate::state_store::{JournalLine, StateStore};
use crate::write_mode::RunWriteMode;
use coalesce_connectors::{
    observed_from_depot_jobs, observed_with_retry_pass, DepotConnector, GitHubConnector,
    MemoryConnector,
};
use coalesce_effects::{CiRunId, CommandDispatcher, EffectsError};
use coalesce_engine::reconcile::{HostReconcileView, HostSuiteState};
use coalesce_engine::{Engine, EngineCommand, EngineEvent, Revision};
use std::collections::VecDeque;
use thiserror::Error;

fn shadow_observe_events_for_skipped(
    host: &HostReconcileView,
    cmd: &EngineCommand,
) -> Vec<EngineEvent> {
    match cmd {
        EngineCommand::StartBatch { batch, .. } => host
            .batch_runs
            .iter()
            .find(|r| r.batch == *batch)
            .and_then(|r| r.revision.clone())
            .map(|revision| {
                vec![EngineEvent::BatchRevisionReady {
                    batch: *batch,
                    revision,
                }]
            })
            .unwrap_or_default(),
        EngineCommand::RunCi { batch, .. } => host
            .batch_runs
            .iter()
            .find(|r| r.batch == *batch)
            .map(|r| match &r.suite {
                HostSuiteState::Passed => vec![EngineEvent::BatchCiPassed { batch: *batch }],
                HostSuiteState::Failed { reason, kind } => vec![EngineEvent::BatchCiFailed {
                    batch: *batch,
                    reason: reason.clone(),
                    kind: *kind,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                _ => vec![],
            })
            .unwrap_or_default(),
        EngineCommand::LandTestedRevision { pull_requests, .. } => pull_requests
            .iter()
            .filter(|pr| host.merged_pull_requests.contains(pr))
            .map(|pr| EngineEvent::MergeSucceeded { pr: *pr })
            .collect(),
        _ => vec![],
    }
}

pub type HostDispatcher = CommandDispatcher<GitHubConnector, DepotConnector, GitHubConnector>;

pub type GitHubActionsDispatcher =
    CommandDispatcher<GitHubConnector, GitHubConnector, GitHubConnector>;

#[allow(clippy::large_enum_variant)]
pub enum HostDispatcherKind {
    Depot(HostDispatcher),
    Actions(GitHubActionsDispatcher),
}

impl HostDispatcherKind {
    pub async fn dispatch(&self, cmd: EngineCommand) -> Result<Vec<EngineEvent>, EffectsError> {
        match self {
            HostDispatcherKind::Depot(d) => d.dispatch(cmd).await,
            HostDispatcherKind::Actions(d) => d.dispatch(cmd).await,
        }
    }
}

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

fn latest_ci_run_for_batch(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
) -> Result<Option<CiRunId>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let mut last = None;
    for line in &journal {
        if line.kind == "ci_run_started"
            && line.detail.get("batch").and_then(|v| v.as_u64()) == Some(batch.0 as u64)
        {
            if let Some(run) = line.detail.get("run").and_then(|v| v.as_str()) {
                last = Some(CiRunId(run.to_string()));
            }
        }
    }
    Ok(last)
}

fn batch_failed_from_journal(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
) -> Result<Vec<String>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    for line in journal.iter().rev() {
        if line.kind != "failure_observed" {
            continue;
        }
        if line.detail.get("batch").and_then(|v| v.as_u64()) != Some(batch.0 as u64) {
            continue;
        }
        let failed = line
            .detail
            .get("batch_failed")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(failed);
    }
    Ok(Vec::new())
}

fn journal_failure_observed(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
    run: &CiRunId,
    observed: &coalesce_connectors::ObservedCiFailure,
) -> Result<(), EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "failure_observed".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": run.0,
                "batch_failed": observed.batch_failed,
                "develop_failed": observed.develop_failed,
                "deterministic": observed.deterministic,
                "log_len": observed.log_excerpt.len(),
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(())
}

fn journal_failure_attribution(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
    bundle: &coalesce_effects::FailureAttributionBundle,
) -> Result<(), EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "failure_attribution".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "order": bundle.belief.order,
                "scores": bundle.belief.scores,
                "evidence_deltas": bundle.failure_evidence.deltas,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(())
}

async fn ci_observed_failure(
    ci: &HostCi<'_>,
    run: &CiRunId,
) -> Result<(coalesce_connectors::ObservedCiFailure, String), EffectsError> {
    let log_text = ci
        .fetch_run_log(run)
        .await
        .map(|l| l.text)
        .unwrap_or_default();
    let jobs = match ci {
        HostCi::Depot(d) => d.per_job_results(run).await.unwrap_or_default(),
        HostCi::GitHubActions(_) => Vec::new(),
    };
    let observed = observed_from_depot_jobs(&jobs, &log_text);
    Ok((observed, log_text))
}

/// One same-tree CI redispatch after failure (checklist B8).
#[allow(clippy::too_many_arguments)]
async fn maybe_redispatch_for_flake(
    store: &StateStore,
    ci: &HostCi<'_>,
    batch: coalesce_engine::BatchId,
    revision: Revision,
    opts: &RunOptions<'_>,
    run: CiRunId,
    observed: coalesce_connectors::ObservedCiFailure,
    log_text: String,
) -> Result<(coalesce_connectors::ObservedCiFailure, String, CiRunId), EffectsError> {
    if !opts.flake_redispatch {
        return Ok((observed, log_text, run));
    }
    let retry_run = ci.trigger_batch(batch, revision).await?;
    store
        .append_journal(&JournalLine {
            kind: "ci_retry_started".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": retry_run.0,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    match ci.poll_until_complete(&retry_run).await? {
        coalesce_effects::CiStatus::Passed => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_retry_passed".into(),
                    detail: serde_json::json!({ "batch": batch.0 }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            Ok((observed_with_retry_pass(observed), log_text, run))
        }
        coalesce_effects::CiStatus::Failed { .. } => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_retry_failed".into(),
                    detail: serde_json::json!({ "batch": batch.0 }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            let (retry_observed, retry_log) = ci_observed_failure(ci, &retry_run).await?;
            Ok((retry_observed, retry_log, retry_run))
        }
        _ => Ok((observed, log_text, run)),
    }
}

#[allow(clippy::too_many_arguments)]
async fn maybe_analyze_depot_failure(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    _run: &CiRunId,
    batch: coalesce_engine::BatchId,
    reason: &str,
    observed: &coalesce_connectors::ObservedCiFailure,
    opts: &RunOptions<'_>,
) -> Result<Option<crate::failure_pipeline::FailurePipelineResult>, CommandExecError> {
    let tip_failed = tip_failed_tests_from_store(store);
    if let Some(workspace) = opts.failure_workspace {
        let case = blame_case_for_batch(
            github,
            engine.snapshot(),
            batch,
            observed,
            &tip_failed,
            Some(workspace),
        )
        .await?;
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
#[allow(clippy::too_many_arguments)]
async fn dispatch_run_ci(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    batch: coalesce_engine::BatchId,
    revision: coalesce_engine::Revision,
    opts: &RunOptions<'_>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let run = if let Some(existing) = latest_ci_run_for_batch(store, batch)? {
        existing
    } else {
        let run = ci.trigger_batch(batch, revision.clone()).await?;
        store
            .append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({ "batch": batch.0, "run": run.0 }),
            })
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        run
    };

    let status = ci.poll_until_complete(&run).await?;
    let tip_failed = tip_failed_tests_from_store(store);
    let (mut events, observed, log_text, active_run) = match status {
        coalesce_effects::CiStatus::Passed => (
            vec![EngineEvent::BatchCiPassed { batch }],
            None,
            String::new(),
            run,
        ),
        coalesce_effects::CiStatus::Failed { reason } => {
            let (observed, log_text) = ci_observed_failure(ci, &run).await?;
            let (observed, log_text, active_run) = maybe_redispatch_for_flake(
                store,
                ci,
                batch,
                revision,
                opts,
                run.clone(),
                observed,
                log_text,
            )
            .await?;
            journal_failure_observed(store, batch, &active_run, &observed)?;
            use coalesce_connectors::TipCheckOutcome;
            if matches!(
                github
                    .tip_check_outcome(&engine.snapshot().target_head_revision)
                    .await,
                Ok(TipCheckOutcome::Pending)
            ) {
                store
                    .append_journal(&JournalLine {
                        kind: "ci_poll_deferred".into(),
                        detail: serde_json::json!({
                            "batch": batch.0,
                            "run": run.0,
                            "reason": "target branch checks still running",
                        }),
                    })
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
                return Ok(vec![]);
            }
            let mut kind = if observed.deterministic == Some(false) {
                coalesce_engine::CiFailureKind::Transient
            } else {
                coalesce_engine::CiFailureKind::Unknown
            };
            if let Ok(TipCheckOutcome::Failed(tip_failures)) = github
                .tip_check_outcome(&engine.snapshot().target_head_revision)
                .await
            {
                let overlap = observed.batch_failed.iter().any(|f| {
                    tip_failures
                        .iter()
                        .any(|t| t == f || f.contains(t.as_str()) || t.contains(f))
                });
                if overlap {
                    kind = coalesce_engine::CiFailureKind::BrokenBase;
                }
            }
            (
                vec![EngineEvent::BatchCiFailed {
                    batch,
                    reason: reason.clone(),
                    kind,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                Some(observed),
                log_text,
                active_run,
            )
        }
        coalesce_effects::CiStatus::Cancelled { reason } => {
            let (observed, log_text) = ci_observed_failure(ci, &run).await?;
            journal_failure_observed(store, batch, &run, &observed)?;
            (
                vec![EngineEvent::BatchCiFailed {
                    batch,
                    reason: reason.clone(),
                    kind: coalesce_engine::CiFailureKind::Unknown,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                Some(observed),
                log_text,
                run,
            )
        }
        coalesce_effects::CiStatus::Transient { reason } => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_poll_deferred".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "run": run.0,
                        "reason": reason,
                    }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            return Ok(vec![]);
        }
    };

    if let Some(observed) = observed.as_ref() {
        if let Some(workspace) = opts.failure_workspace {
            if let Ok(Some(bundle)) = attribution_bundle_for_batch(
                github,
                engine.snapshot(),
                batch,
                observed,
                &tip_failed,
                &log_text,
                workspace,
            )
            .await
            {
                events[0] = merge_attribution_into_failed(events[0].clone(), &bundle);
                journal_failure_attribution(store, batch, &bundle)?;
            }
        }
        if opts.failure_workspace.is_some() || opts.failure_fixture.is_some() {
            let reason = match &events[0] {
                EngineEvent::BatchCiFailed { reason, .. } => reason.as_str(),
                _ => "ci failed",
            };
            let _ = maybe_analyze_depot_failure(
                store,
                github,
                engine,
                &active_run,
                batch,
                reason,
                observed,
                opts,
            )
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        }
    }

    Ok(events)
}

async fn dispatch_run_tip_checks(
    store: &StateStore,
    ci: &HostCi<'_>,
    batch: coalesce_engine::BatchId,
    base_revision: Revision,
) -> Result<Vec<EngineEvent>, EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "tip_validation_started".into(),
            detail: serde_json::json!({ "batch": batch.0, "revision": base_revision.0 }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    let batch_failed = batch_failed_from_journal(store, batch)?;
    let run = ci.trigger_tip_check(base_revision).await?;
    let status = ci.poll_until_complete(&run).await?;
    let tip_failed = match status {
        coalesce_effects::CiStatus::Failed { .. }
        | coalesce_effects::CiStatus::Cancelled { .. } => {
            let (observed, _) = ci_observed_failure(ci, &run).await?;
            observed.batch_failed
        }
        coalesce_effects::CiStatus::Transient { reason } => {
            store
                .append_journal(&JournalLine {
                    kind: "tip_validation_deferred".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "reason": reason,
                    }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            return Ok(vec![]);
        }
        coalesce_effects::CiStatus::Passed => Vec::new(),
    };
    store
        .append_journal(&JournalLine {
            kind: "tip_validation_complete".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": run.0,
                "tip_failed": tip_failed,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    Ok(vec![EngineEvent::TipValidationComplete {
        batch,
        batch_failed,
        tip_failed,
    }])
}

async fn dispatch_one(
    store: &StateStore,
    dispatcher: &HostDispatcherKind,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    cmd: EngineCommand,
) -> Result<Vec<EngineEvent>, EffectsError> {
    match cmd {
        EngineCommand::RunCi { batch, revision } if opts.write_mode.dispatches_ci() => {
            dispatch_run_ci(store, github, ci, engine, batch, revision, opts).await
        }
        EngineCommand::RunTipChecks {
            batch,
            base_revision,
        } if opts.write_mode.dispatches_ci() => {
            dispatch_run_tip_checks(store, ci, batch, base_revision).await
        }
        other => dispatcher.dispatch(other).await,
    }
}

/// After each reconcile `step`, drain emitted commands (start batch → CI → land).
#[allow(clippy::too_many_arguments)]
pub async fn drain_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    host: &HostReconcileView,
    observe_github: Option<&GitHubConnector>,
    observe_depot: Option<&DepotConnector>,
    dispatcher: Option<&HostDispatcherKind>,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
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
        if !opts.write_mode.may_dispatch(&cmd) {
            let kind = if opts.write_mode == RunWriteMode::ShadowSimulate {
                "command_shadow_skipped"
            } else {
                "command_skipped_dry_run"
            };
            journal_command(store, kind, &cmd)?;
            if opts.write_mode == RunWriteMode::ShadowObserve {
                for event in shadow_observe_events_for_skipped(host, &cmd) {
                    if let EngineEvent::BatchCiFailed { batch, reason, .. } = &event {
                        if opts.failure_fixture.is_some() {
                            if let Some(fixture) = opts.failure_fixture {
                                let pipeline = run_failure_pipeline(fixture)?;
                                journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                            }
                        } else if opts.failure_workspace.is_some() {
                            let _ = crate::failure_observe::record_failure_decision(
                                store,
                                host,
                                observe_github,
                                observe_depot,
                                engine,
                                *batch,
                                reason,
                                opts.failure_fixture,
                                opts.failure_workspace,
                            )
                            .await;
                        }
                    }
                    let step = engine.step(event)?;
                    for next in step.commands {
                        pending.push_back(next);
                    }
                }
            }
            continue;
        }
        if defer_speculative_tree_if_needed(store, engine, &cmd)? {
            deferred_tree = Some(cmd);
            continue;
        }
        let Some(dispatcher) = dispatcher else {
            return Err(CommandExecError::Effects(EffectsError::Ci(
                "shadow observe cannot dispatch live commands".into(),
            )));
        };
        journal_command(store, "command_dispatched", &cmd)?;
        let events = dispatch_one(store, dispatcher, github, ci, engine, opts, cmd).await?;
        executed += 1;
        for event in events {
            if let EngineEvent::BatchCiFailed { batch, reason, .. } = &event {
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

pub type MemoryDispatcher = CommandDispatcher<MemoryConnector, MemoryConnector, MemoryConnector>;

/// Memory ports for integration tests (shadow-run #14).
pub async fn drain_memory_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    memory: &MemoryConnector,
    opts: &RunOptions<'_>,
    initial: Vec<EngineCommand>,
) -> Result<usize, CommandExecError> {
    let dispatcher = CommandDispatcher::new(memory.clone(), memory.clone(), memory.clone());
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
        if !opts.write_mode.may_dispatch(&cmd) {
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
