//! One host tick: load state → reconcile → step → persist → failure pipeline on CI fail.

use crate::command_exec::{drain_command_queue, CommandExecError, HostDispatcherKind};
use crate::decision_apply::{engine_events_from_decision, pending_decisions_from_journal};
use crate::failure_attribution::{attribution_bundle_for_batch, merge_attribution_into_failed};
use crate::failure_observe::failure_pipeline_from_depot_run;
use crate::failure_pipeline::{
    journal_failure_pipeline, run_failure_pipeline, FailurePipelineError,
};
use crate::host_ci::HostCi;
use crate::state_store::{JournalLine, StateStore, StateStoreError};
use coalesce_blame::BatchOutcomeDecision;
use coalesce_connectors::ci_run_id_from_host;
use coalesce_connectors::observed_from_depot_jobs;
use coalesce_effects::{CiLogPort, CiRunId, CommandDispatcher, EffectsError};
use coalesce_engine::reconcile::HostReconcileView;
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
    #[error("command exec: {0}")]
    Commands(#[from] CommandExecError),
    #[error("effects: {0}")]
    Effects(#[from] EffectsError),
    #[error("failure attribution: {0}")]
    Attribution(#[from] crate::failure_attribution::FailureAttributionError),
    #[error("host sync: {0}")]
    HostSync(String),
}

async fn enrich_batch_ci_failed_from_host(
    store: &StateStore,
    event: EngineEvent,
    host: &HostReconcileView,
    observe: &HostObserve,
    engine: &Engine,
    opts: &RunOptions<'_>,
) -> Result<EngineEvent, RunLoopError> {
    let EngineEvent::BatchCiFailed {
        batch,
        culprit_belief,
        ..
    } = &event
    else {
        return Ok(event);
    };
    if culprit_belief.is_some() {
        return Ok(event);
    }
    let Some(workspace) = opts.failure_workspace else {
        return Ok(event);
    };
    let Some(run_key) = ci_run_id_from_host(host, *batch) else {
        return Ok(event);
    };
    let run = CiRunId(run_key);
    let jobs = if let Some(ref depot) = observe.depot {
        depot.per_job_results(&run).await?
    } else {
        Vec::new()
    };
    let log_text = if let Some(ref depot) = observe.depot {
        depot
            .fetch_run_log(&run)
            .await
            .map(|l| l.text)
            .unwrap_or_default()
    } else {
        observe
            .github
            .fetch_run_log(&run)
            .await
            .map(|l| l.text)
            .unwrap_or_default()
    };
    let observed = observed_from_depot_jobs(&jobs, &log_text);
    let Some(bundle) = attribution_bundle_for_batch(
        &observe.github,
        engine.snapshot(),
        *batch,
        &observed,
        &host.tip_failed_tests,
        &log_text,
        workspace,
    )
    .await?
    else {
        return Ok(event);
    };
    store.append_journal(&JournalLine {
        kind: "failure_attribution".into(),
        detail: serde_json::json!({
            "batch": batch.0,
            "source": "reconcile_host",
            "order": bundle.belief.order,
            "scores": bundle.belief.scores,
        }),
    })?;
    Ok(merge_attribution_into_failed(event, &bundle))
}

#[derive(Debug)]
pub struct RunTickOutput {
    pub decisions: Vec<BatchOutcomeDecision>,
    pub command_count: usize,
}

pub struct RunOptions<'a> {
    pub write_mode: crate::write_mode::RunWriteMode,
    pub failure_fixture: Option<&'a Path>,
    /// Live repo checkout at the batch revision (import blame for production failures).
    pub failure_workspace: Option<&'a Path>,
    /// Re-dispatch batch CI once on failure; pass on retry ⇒ flake (checklist B8).
    pub flake_redispatch: bool,
}

impl<'a> RunOptions<'a> {
    pub fn dry_run(&self) -> bool {
        self.write_mode == crate::write_mode::RunWriteMode::DryRun
    }
}

pub struct HostRuntime {
    pub github: coalesce_connectors::GitHubConnector,
    pub depot: Option<coalesce_connectors::DepotConnector>,
    dispatcher: HostDispatcherKind,
}

/// GitHub + optional Depot read-only (host sync + failure classification).
pub struct HostObserve {
    pub github: coalesce_connectors::GitHubConnector,
    pub depot: Option<coalesce_connectors::DepotConnector>,
}

impl HostObserve {
    pub fn new(
        github: coalesce_connectors::GitHubConnector,
        depot: Option<coalesce_connectors::DepotConnector>,
    ) -> Self {
        Self { github, depot }
    }
}

impl HostRuntime {
    pub fn with_depot(
        github: coalesce_connectors::GitHubConnector,
        depot: coalesce_connectors::DepotConnector,
    ) -> Self {
        let dispatcher = HostDispatcherKind::Depot(CommandDispatcher::new(
            github.clone(),
            depot.clone(),
            github.clone(),
        ));
        Self {
            github,
            depot: Some(depot),
            dispatcher,
        }
    }

    pub fn with_github_actions(github: coalesce_connectors::GitHubConnector) -> Self {
        let dispatcher = HostDispatcherKind::Actions(CommandDispatcher::new(
            github.clone(),
            github.clone(),
            github.clone(),
        ));
        Self {
            github,
            depot: None,
            dispatcher,
        }
    }

    pub fn ci(&self) -> HostCi<'_> {
        match &self.depot {
            Some(d) => HostCi::Depot(d),
            None => HostCi::GitHubActions(&self.github),
        }
    }

    pub fn dispatcher(&self) -> &HostDispatcherKind {
        &self.dispatcher
    }
}

/// Advance engine toward `host`, persist snapshot, journal reconcile + classify + decision.
pub async fn run_tick(
    store: &StateStore,
    host: &coalesce_engine::reconcile::HostReconcileView,
    opts: &RunOptions<'_>,
    runtime: Option<&HostRuntime>,
    observe: Option<&HostObserve>,
) -> Result<RunTickOutput, RunLoopError> {
    let head = store.load_snapshot_head()?;
    let store_generation = head.as_ref().map(|h| h.generation).unwrap_or(0);
    let prior = head.as_ref().map(|h| h.snap.clone());
    let mut engine = head
        .map(|h| Engine::from_snapshot(h.snap))
        .unwrap_or_else(|| Engine::new(EngineConfig::default()));
    let mut decisions = Vec::new();
    let mut command_count = 0usize;

    let journal = store.read_journal()?;
    for pending in pending_decisions_from_journal(&journal) {
        decisions.push(pending.decision.clone());
        for event in
            engine_events_from_decision(pending.batch, &pending.decision, engine.snapshot())
        {
            let step = engine.step(event)?;
            if let Some(rt) = runtime {
                command_count += drain_command_queue(
                    &mut engine,
                    store,
                    rt.dispatcher(),
                    &rt.github,
                    &rt.ci(),
                    opts,
                    step.commands,
                )
                .await?;
            } else {
                command_count += step.commands.len();
            }
        }
        store.append_journal(&JournalLine {
            kind: "decision_applied".into(),
            detail: serde_json::json!({
                "batch": pending.batch.0,
                "journal_index": pending.journal_index,
                "reject": pending.decision.reject,
                "retry": pending.decision.retry,
            }),
        })?;
    }

    let plan = reconcile_to_events(prior.as_ref(), host);

    store.append_journal(&JournalLine {
        kind: "reconcile_plan".into(),
        detail: serde_json::json!({ "event_count": plan.events.len() }),
    })?;

    for event in &plan.events {
        let event = if let Some(obs) = observe.as_ref() {
            enrich_batch_ci_failed_from_host(store, event.clone(), host, obs, &engine, opts).await?
        } else {
            event.clone()
        };
        if let EngineEvent::BatchCiFailed { batch, reason, .. } = &event {
            if let Some(fixture) = opts.failure_fixture {
                let pipeline = run_failure_pipeline(fixture)?;
                journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                decisions.push(pipeline.decision);
            } else if let (Some(ws), Some(obs)) = (opts.failure_workspace, observe) {
                if let (Some(run_key), Some(ref depot)) =
                    (ci_run_id_from_host(host, *batch), &obs.depot)
                {
                    if let Some(depot_id) = run_key.strip_prefix("depot-run-") {
                        match failure_pipeline_from_depot_run(
                            &obs.github,
                            depot,
                            &engine,
                            *batch,
                            depot_id,
                            &host.tip_failed_tests,
                            ws,
                        )
                        .await
                        {
                            Ok(pipeline) => {
                                journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                                decisions.push(pipeline.decision);
                            }
                            Err(e) => {
                                store.append_journal(&JournalLine {
                                    kind: "failure_observe_error".into(),
                                    detail: serde_json::json!({
                                        "batch": batch.0,
                                        "error": e.to_string(),
                                    }),
                                })?;
                            }
                        }
                    }
                }
            }
        }
        let step = engine.step(event)?;
        if let Some(rt) = runtime {
            command_count += drain_command_queue(
                &mut engine,
                store,
                rt.dispatcher(),
                &rt.github,
                &rt.ci(),
                opts,
                step.commands,
            )
            .await?;
        } else {
            command_count += step.commands.len();
            if !opts.write_mode.dispatches_commands() {
                for cmd in &step.commands {
                    store.append_journal(&JournalLine {
                        kind: "command_skipped_dry_run".into(),
                        detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
                    })?;
                }
            }
        }
    }

    let result_snapshot = engine.snapshot().clone();
    let new_generation = store.save_snapshot_cas(&result_snapshot, store_generation)?;
    store.append_journal(&JournalLine {
        kind: "snapshot_saved".into(),
        detail: serde_json::json!({
            "queue_len": result_snapshot.queue.len(),
            "generation": new_generation,
        }),
    })?;

    Ok(RunTickOutput {
        decisions,
        command_count,
    })
}
