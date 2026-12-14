//! One host tick: load state → reconcile → step → persist → failure pipeline on CI fail.

use crate::command_exec::{drain_command_queue, CommandExecError, HostDispatcherKind};
use crate::decision_apply::{
    decision_still_applies, engine_events_from_decision, pending_decisions_from_journal,
};
use crate::failure_attribution::{attribution_bundle_for_batch, merge_attribution_into_failed};
use crate::failure_pipeline::FailurePipelineError;
use crate::host_ci::HostCi;
use crate::isolation_evidence::{
    pending_tip_runs, recheck_due, target_recheck_attempts, target_recheck_interval,
    FAST_TARGET_RECHECKS,
};
use crate::state_store::{JournalLine, StateStore, StateStoreError};
use crate::write_mode::RunWriteMode;
use coalesce_blame::BatchOutcomeDecision;
use coalesce_connectors::ci_run_id_from_host;
use coalesce_connectors::observed_from_depot_jobs;
use coalesce_effects::{CiLogPort, CiRunId, CommandDispatcher, EffectsError, NotifyPort};
use coalesce_engine::reconcile::HostReconcileView;
use coalesce_engine::{reconcile_to_events, CiFailureKind, Engine, EngineConfig, EngineEvent};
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
    /// How long to keep reading an unfinished target run before its result counts as
    /// unknown (evict nobody). `None`: 30 minutes.
    pub target_run_limit_secs: Option<u64>,
    /// How long PRs held for a red or unknown target wait before they are tested again on
    /// the same target revision. `None`: 15 minutes.
    pub target_recheck_secs: Option<u64>,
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

    pub fn ci(&self) -> HostCi<'_> {
        match &self.depot {
            Some(d) => HostCi::Depot(d),
            None => HostCi::GitHubActions(&self.github),
        }
    }
}

async fn drain_after_step(
    engine: &mut Engine,
    store: &StateStore,
    host: &HostReconcileView,
    opts: &RunOptions<'_>,
    runtime: Option<&HostRuntime>,
    observe: Option<&HostObserve>,
    commands: Vec<coalesce_engine::EngineCommand>,
) -> Result<usize, RunLoopError> {
    if let Some(rt) = runtime {
        return drain_command_queue(
            engine,
            store,
            host,
            observe.map(|o| &o.github),
            observe.and_then(|o| o.depot.as_ref()),
            Some(rt.dispatcher()),
            &rt.github,
            &rt.ci(),
            opts,
            commands,
        )
        .await
        .map_err(RunLoopError::from);
    }
    if opts.write_mode == RunWriteMode::ShadowObserve {
        let Some(obs) = observe else {
            let n = commands.len();
            for cmd in &commands {
                store.append_journal(&JournalLine {
                    kind: "command_skipped_dry_run".into(),
                    detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
                })?;
            }
            return Ok(n);
        };
        return drain_command_queue(
            engine,
            store,
            host,
            Some(&obs.github),
            obs.depot.as_ref(),
            None,
            &obs.github,
            &obs.ci(),
            opts,
            commands,
        )
        .await
        .map_err(RunLoopError::from);
    }
    let n = commands.len();
    if !opts.write_mode.dispatches_commands() {
        for cmd in &commands {
            store.append_journal(&JournalLine {
                kind: "command_skipped_dry_run".into(),
                detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
            })?;
        }
    }
    Ok(n)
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

pub(crate) const DEFAULT_TARGET_RECHECK_SECS: u64 = 15 * 60;
const RED_TARGET_NOTICE: &str = "red_target_slow_rechecks_notice";
const UNKNOWN_TARGET_NOTICE: &str = "unknown_target_slow_rechecks_notice";

async fn notify_slow_target_rechecks(
    store: &StateStore,
    github: &coalesce_connectors::GitHubConnector,
    snapshot: &coalesce_engine::EngineSnapshot,
    journal: &[JournalLine],
    interval: u64,
) -> Result<(), StateStoreError> {
    use coalesce_engine::QueueItemStatus;

    let tip = &snapshot.target_head_revision;
    let notice = if snapshot.target_branch_red {
        RED_TARGET_NOTICE
    } else {
        UNKNOWN_TARGET_NOTICE
    };
    if journal
        .iter()
        .any(|line| line.kind == notice && line.detail["revision"].as_str() == Some(&tip.0))
    {
        return Ok(());
    }
    let Some(item) = snapshot
        .queue
        .iter()
        .filter(|item| {
            !matches!(
                item.status,
                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
            )
        })
        .min_by_key(|item| {
            !snapshot.target_branch_red && !snapshot.held_until_target_moves.contains(&item.pr)
        })
    else {
        return Ok(());
    };
    store.append_journal(&JournalLine {
        kind: notice.into(),
        detail: serde_json::json!({"revision": tip.0, "pr": item.pr.0, "interval": interval}),
    })?;
    let message = if snapshot.target_branch_red {
        format!("The target is still failing after {FAST_TARGET_RECHECKS} rechecks. The queue is paused and will recheck the target every {interval} seconds.")
    } else {
        format!("Target health is still unknown after {FAST_TARGET_RECHECKS} rechecks. Affected batches remain held and the queue will recheck the target every {interval} seconds.")
    };
    if let Err(error) = github.queue_message(item.pr, &message).await {
        tracing::warn!(pr = item.pr.0, %error, "could not confirm target recheck comment");
    }
    Ok(())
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
        .map(|mut h| {
            if runtime.is_some() && opts.write_mode.writes_github_outcomes() {
                h.snap.config.solo_unknown_tip_validation = true;
            }
            Engine::from_snapshot(h.snap)
        })
        .unwrap_or_else(|| Engine::new(EngineConfig::default()));
    let mut decisions = Vec::new();
    let mut command_count = 0usize;

    let formation_step = engine.step(EngineEvent::FormationDeadlineElapsed {
        force_partial: true,
    })?;
    command_count += drain_after_step(
        &mut engine,
        store,
        host,
        opts,
        runtime,
        observe,
        formation_step.commands,
    )
    .await?;

    if let Some(rt) = runtime {
        if opts.write_mode.dispatches_ci() {
            let events = crate::command_exec::resume_pending_tip_runs(
                store,
                &rt.github,
                &rt.ci(),
                &engine,
                opts,
            )
            .await?;
            for event in events {
                let step = engine.step(event)?;
                command_count += drain_after_step(
                    &mut engine,
                    store,
                    host,
                    opts,
                    runtime,
                    observe,
                    step.commands,
                )
                .await?;
            }
            let events =
                crate::command_exec::held_pull_request_events(store, &rt.github, &engine).await?;
            for event in events {
                let step = engine.step(event)?;
                command_count += drain_after_step(
                    &mut engine,
                    store,
                    host,
                    opts,
                    runtime,
                    observe,
                    step.commands,
                )
                .await?;
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let ordered_available = !engine.snapshot().order_held.is_empty()
                && rt.ci().ordered_workflow(&rt.github).await.is_some();
            let due = crate::ordered_validation::release_due_orders(
                store,
                engine.snapshot(),
                now,
                ordered_available,
            )?;
            for event in due {
                let step = engine.step(event)?;
                command_count += drain_after_step(
                    &mut engine,
                    store,
                    host,
                    opts,
                    runtime,
                    observe,
                    step.commands,
                )
                .await?;
            }
            let interval = opts
                .target_recheck_secs
                .unwrap_or(DEFAULT_TARGET_RECHECK_SECS);
            let snapshot = engine.snapshot();
            let tip = &snapshot.target_head_revision;
            let journal = store.read_journal()?;
            let attempts = target_recheck_attempts(&journal, &tip.0);
            let recheck_interval = target_recheck_interval(interval, attempts);
            let waiting_for_target = snapshot.batches.iter().any(|batch| {
                matches!(batch.status, coalesce_engine::BatchStatus::Testing { .. })
                    && crate::command_exec::batch_waiting_for_target_health(&journal, batch.id)
            });
            let conflicting_host_failure = !host.tip_failed_tests.is_empty()
                && crate::isolation_evidence::last_target_health(&journal, &tip.0) == Some(true);
            let needs_recheck = (snapshot.target_branch_red
                || conflicting_host_failure
                || waiting_for_target
                || snapshot.held_until_target_moves.iter().any(|pr| {
                    !snapshot.flake_held.contains(pr)
                        && !snapshot.interaction_held.contains(pr)
                        && !snapshot.order_held.contains(pr)
                        && !snapshot.target_validation_held.contains(pr)
                        && !snapshot
                            .dependency_cycles
                            .iter()
                            .any(|cycle| cycle.contains(pr))
                }))
                && *tip == host.branch_tip;
            if needs_recheck
                && opts.write_mode.writes_github_outcomes()
                && attempts >= FAST_TARGET_RECHECKS
                && !pending_tip_runs(&journal)
                    .iter()
                    .any(|run| run.batch.is_none() && run.revision == tip.0)
            {
                notify_slow_target_rechecks(
                    store,
                    &rt.github,
                    snapshot,
                    &journal,
                    recheck_interval,
                )
                .await?;
            }
            if needs_recheck && recheck_due(&journal, now, recheck_interval) {
                let events =
                    crate::command_exec::start_target_health_check(store, &rt.ci(), tip, true)
                        .await?;
                for event in events {
                    let step = engine.step(event)?;
                    command_count += drain_after_step(
                        &mut engine,
                        store,
                        host,
                        opts,
                        runtime,
                        observe,
                        step.commands,
                    )
                    .await?;
                }
            }
        }
    }

    let journal = store.read_journal()?;
    for pending in pending_decisions_from_journal(&journal) {
        // Live eviction is emitted by the engine after corroborating isolated and target CI.
        let engine_validates_rejects = runtime.is_some()
            && opts.write_mode.dispatches_ci()
            && !pending.decision.reject.is_empty();
        if engine_validates_rejects
            || !decision_still_applies(engine.snapshot(), pending.batch)
            || crate::command_exec::flake_confirmation_tests(&journal, pending.batch).is_some()
            || pending.decision.reject.iter().any(|pr| {
                engine
                    .snapshot()
                    .awaiting_target_run
                    .contains(&coalesce_engine::PullRequestId(*pr))
                    || engine
                        .snapshot()
                        .flake_held
                        .contains(&coalesce_engine::PullRequestId(*pr))
                    || engine
                        .snapshot()
                        .interaction_held
                        .contains(&coalesce_engine::PullRequestId(*pr))
            })
        {
            store.append_journal(&JournalLine {
                kind: "decision_applied".into(),
                detail: serde_json::json!({
                    "batch": pending.batch.0,
                    "journal_index": pending.journal_index,
                    "skipped": if engine_validates_rejects { "live rejection requires engine validation" } else { "batch settled or held" },
                }),
            })?;
            continue;
        }
        decisions.push(pending.decision.clone());
        for event in
            engine_events_from_decision(pending.batch, &pending.decision, engine.snapshot())
        {
            let step = engine.step(event)?;
            command_count += drain_after_step(
                &mut engine,
                store,
                host,
                opts,
                runtime,
                observe,
                step.commands,
            )
            .await?;
        }
        for pr in &pending.decision.reject {
            store.append_journal(&JournalLine {
                kind: "pr_evicted".into(),
                detail: serde_json::json!({
                    "batch": pending.batch.0,
                    "pr": pr,
                }),
            })?;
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

    let confirmed_target_pass = opts.write_mode.dispatches_ci()
        && crate::isolation_evidence::last_target_health(
            &store.read_journal()?,
            &host.branch_tip.0,
        ) == Some(true);
    let effective_host;
    let host_for_plan = if confirmed_target_pass && !host.tip_failed_tests.is_empty() {
        // Host observations can still list the earlier failed run at this exact commit.
        effective_host = HostReconcileView {
            tip_failed_tests: Vec::new(),
            ..host.clone()
        };
        &effective_host
    } else {
        host
    };
    let mut plan = reconcile_to_events(prior.as_ref(), host_for_plan);
    if confirmed_target_pass
        && (engine.snapshot().target_branch_red
            || !engine.snapshot().held_until_target_moves.is_empty())
    {
        plan.events.push(EngineEvent::TargetHealthChecked {
            revision: host.branch_tip.clone(),
            passed: true,
        });
    }

    store.append_journal(&JournalLine {
        kind: "reconcile_plan".into(),
        detail: serde_json::json!({ "event_count": plan.events.len() }),
    })?;

    let scoped_probes: std::collections::BTreeSet<_> =
        if opts.write_mode.dispatches_ci() && runtime.is_some() {
            store
                .read_journal()?
                .iter()
                .filter(|line| line.kind == "scoped_probe_started")
                .filter_map(|line| u32::try_from(line.detail["batch"].as_u64()?).ok())
                .map(coalesce_engine::BatchId)
                .collect()
        } else {
            Default::default()
        };
    for event in &plan.events {
        if opts.write_mode.dispatches_ci() {
            if matches!(event,
                EngineEvent::BatchCiPassed { batch } | EngineEvent::BatchCiFailed { batch, .. }
                    if scoped_probes.contains(batch)
            ) {
                continue;
            }
            if matches!(event, EngineEvent::TargetBranchAdvanced { .. }) {
                let journal = store.read_journal()?;
                let confirming: Vec<_> = engine
                    .snapshot()
                    .batches
                    .iter()
                    .map(|row| row.id)
                    .filter(|batch| crate::command_exec::flake_retry_pending(&journal, *batch))
                    .collect();
                for batch in confirming {
                    engine.retain_isolated_failure_confirmation(batch);
                }
            }
            if let EngineEvent::BatchCiPassed { batch } = event {
                // A host status can reflect the first rerun while verification is ongoing.
                // Let the runner resolve any retry sequence it owns.
                if store.read_journal()?.iter().any(|line| {
                    line.kind == "ci_retry_started"
                        && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
                }) {
                    continue;
                }
            }
            if let EngineEvent::BatchCiFailed { batch, .. } = event {
                let journal = store.read_journal()?;
                let waiting_for_target =
                    crate::command_exec::batch_waiting_for_target_health(&journal, *batch);
                if waiting_for_target || crate::command_exec::flake_retry_pending(&journal, *batch)
                {
                    continue;
                }
                if runtime.is_some() && crate::command_exec::isolated_pr(&engine, *batch).is_some()
                {
                    if let Some(revision) =
                        engine
                            .snapshot()
                            .batches
                            .iter()
                            .find_map(|row| match &row.status {
                                coalesce_engine::BatchStatus::Testing { revision }
                                    if row.id == *batch =>
                                {
                                    Some(revision.clone())
                                }
                                _ => None,
                            })
                    {
                        command_count += drain_after_step(
                            &mut engine,
                            store,
                            host,
                            opts,
                            runtime,
                            observe,
                            vec![coalesce_engine::EngineCommand::RunCi {
                                batch: *batch,
                                revision,
                            }],
                        )
                        .await?;
                    }
                    continue;
                }
            }
        }
        let held_pass =
            if let (EngineEvent::BatchCiPassed { batch }, Some(runtime)) = (event, runtime) {
                if opts.write_mode.dispatches_ci() {
                    crate::command_exec::isolated_pass_hold(
                        store,
                        &runtime.github,
                        &engine,
                        opts,
                        *batch,
                    )
                    .await?
                } else {
                    None
                }
            } else {
                None
            };
        let event = if let Some(hold) = held_pass {
            hold
        } else if let Some(obs) = observe.as_ref() {
            enrich_batch_ci_failed_from_host(store, event.clone(), host, obs, &engine, opts).await?
        } else {
            event.clone()
        };
        if let EngineEvent::BatchCiFailed {
            batch,
            reason,
            kind,
            ..
        } = &event
        {
            if *kind == CiFailureKind::BrokenBase {
                store.append_journal(&JournalLine {
                    kind: "failure_observe_skipped".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "reason": "target branch red; no blame decision",
                    }),
                })?;
            } else {
                match crate::failure_observe::record_failure_decision(
                    store,
                    host,
                    observe.map(|o| &o.github),
                    observe.and_then(|o| o.depot.as_ref()),
                    &engine,
                    *batch,
                    reason,
                    opts.failure_fixture,
                    opts.failure_workspace,
                )
                .await
                {
                    Ok(Some(d)) => decisions.push(d),
                    Ok(None) => {}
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
        let step = engine.step(event)?;
        command_count += drain_after_step(
            &mut engine,
            store,
            host,
            opts,
            runtime,
            observe,
            step.commands,
        )
        .await?;
    }

    let scoped_runs: Vec<_> = engine
        .snapshot()
        .batches
        .iter()
        .filter_map(|row| match &row.status {
            coalesce_engine::BatchStatus::Testing { revision }
                if scoped_probes.contains(&row.id) =>
            {
                Some(coalesce_engine::EngineCommand::RunCi {
                    batch: row.id,
                    revision: revision.clone(),
                })
            }
            _ => None,
        })
        .collect();
    if !scoped_runs.is_empty() {
        command_count += drain_after_step(
            &mut engine,
            store,
            host,
            opts,
            runtime,
            observe,
            scoped_runs,
        )
        .await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_connectors::{GitHubConfig, GitHubConnector};
    use coalesce_engine::PullRequestId;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn a_recorded_pass_clears_an_old_red_observation_at_the_same_commit() {
        use coalesce_engine::{EngineConfig, Revision};
        let directory = tempfile::tempdir().unwrap();
        let store = StateStore::new(directory.path());
        store.ensure_dir().unwrap();
        let revision = Revision("same-target".into());
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: revision.clone(),
                force: false,
            })
            .unwrap();
        engine
            .step(EngineEvent::TargetHealthChecked {
                revision: revision.clone(),
                passed: false,
            })
            .unwrap();
        store.save_snapshot(engine.snapshot()).unwrap();
        store
            .append_journal(&JournalLine {
                kind: crate::isolation_evidence::TARGET_HEALTH_COMPLETE.into(),
                detail: serde_json::json!({"revision": revision.0, "passed": true}),
            })
            .unwrap();
        let host = HostReconcileView {
            branch_tip: revision,
            tip_failed_tests: vec!["tests/test_queue.py::test_status".into()],
            armed_pull_requests: vec![],
            batch_runs: vec![],
            merged_pull_requests: vec![],
        };
        let opts = RunOptions {
            write_mode: RunWriteMode::ShadowSimulate,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: false,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        run_tick(&store, &host, &opts, None, None).await.unwrap();
        assert!(!store.load_snapshot().unwrap().unwrap().target_branch_red);
        run_tick(&store, &host, &opts, None, None).await.unwrap();
        assert!(!store.load_snapshot().unwrap().unwrap().target_branch_red);
    }

    #[tokio::test]
    async fn a_red_target_recheck_notice_is_posted_once() {
        check_target_notice(
            true,
            "**Merge queue:** The target is still failing after 5 rechecks. The queue is paused and will recheck the target every 3600 seconds.",
        ).await;
    }

    #[tokio::test]
    async fn an_unknown_target_recheck_notice_is_posted_once() {
        check_target_notice(
            false,
            "**Merge queue:** Target health is still unknown after 5 rechecks. Affected batches remain held and the queue will recheck the target every 3600 seconds.",
        ).await;
    }

    async fn check_target_notice(red: bool, message: &str) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/repos/acme/queue/issues/1/comments"))
            .and(body_json(serde_json::json!({
                "body": message
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = StateStore::new(directory.path());
        store.ensure_dir().unwrap();
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::TargetBranchHealth { red })
            .unwrap();
        for _ in 0..2 {
            notify_slow_target_rechecks(
                &store,
                &github,
                engine.snapshot(),
                &store.read_journal().unwrap(),
                3600,
            )
            .await
            .unwrap();
        }
        server.verify().await;
    }
}
