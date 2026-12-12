//! Timed run loop: sync host → tick → sleep (checklist A5).

use crate::run_loop::{run_tick, RunLoopError, RunOptions, RunTickOutput};
use crate::state_store::{JournalLine, StateStore};
use coalesce_engine::reconcile::HostReconcileView;
use serde::Serialize;
use std::future::Future;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize)]
pub struct RunBudgetSummary {
    pub ticks: u32,
    pub commands_executed: usize,
    pub decisions_applied: usize,
    pub elapsed_ms: u64,
    pub budget_ms: u64,
}

#[derive(Clone, Debug)]
pub struct RunBudgetConfig {
    pub budget: Duration,
    pub poll_interval: Duration,
}

/// Repeat [`run_tick`] until the wall-clock budget elapses; refresh host before each tick.
pub async fn run_until_budget<F, Fut>(
    store: &StateStore,
    opts: &RunOptions<'_>,
    runtime: Option<&crate::run_loop::HostRuntime>,
    observe: Option<&crate::run_loop::HostObserve>,
    config: RunBudgetConfig,
    mut refresh_host: F,
) -> Result<RunBudgetSummary, RunLoopError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<HostReconcileView, RunLoopError>>,
{
    let started = Instant::now();
    let deadline = started + config.budget;
    let mut ticks = 0u32;
    let mut commands_executed = 0usize;
    let mut decisions_applied = 0usize;

    while Instant::now() < deadline {
        let host = refresh_host().await?;
        let out = run_tick(store, &host, opts, runtime, observe).await?;
        ticks += 1;
        commands_executed += out.command_count;
        decisions_applied += out.decisions.len();
        store.append_journal(&JournalLine {
            kind: "run_loop_tick".into(),
            detail: serde_json::json!({
                "tick": ticks,
                "commands": out.command_count,
                "decisions": out.decisions.len(),
            }),
        })?;

        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(config.poll_interval.min(deadline - Instant::now())).await;
    }

    Ok(RunBudgetSummary {
        ticks,
        commands_executed,
        decisions_applied,
        elapsed_ms: started.elapsed().as_millis() as u64,
        budget_ms: config.budget.as_millis() as u64,
    })
}

/// Single tick wrapper for consistent summary shape.
pub async fn run_single_tick(
    store: &StateStore,
    host: &HostReconcileView,
    opts: &RunOptions<'_>,
    runtime: Option<&crate::run_loop::HostRuntime>,
    observe: Option<&crate::run_loop::HostObserve>,
) -> Result<RunTickOutput, RunLoopError> {
    run_tick(store, host, opts, runtime, observe).await
}
