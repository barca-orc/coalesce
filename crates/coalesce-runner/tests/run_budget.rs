use coalesce_engine::reconcile::{HostArmedPullRequest, HostReconcileView};
use coalesce_engine::{PullRequestId, Revision};
use coalesce_runner::run_budget::{run_until_budget, RunBudgetConfig};
use coalesce_runner::run_loop::{RunLoopError, RunOptions};
use coalesce_runner::state_store::StateStore;
use coalesce_runner::write_mode::RunWriteMode;
use std::path::PathBuf;
use std::time::Duration;

#[tokio::test]
async fn budget_loop_runs_multiple_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    let host_path: PathBuf = dir.path().join("host.json");
    let host = HostReconcileView {
        branch_tip: Revision("tip".into()),
        armed_pull_requests: vec![HostArmedPullRequest {
            pr: PullRequestId(1),
            priority: 0,
            lane: String::new(),
            integration_deferred: false,
            prerequisites_met: true,
            depends_on: vec![],
            arm_generation: 0,
        }],
        batch_runs: vec![],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    std::fs::write(&host_path, serde_json::to_string(&host).unwrap()).unwrap();

    let opts = RunOptions {
        write_mode: RunWriteMode::DryRun,
        failure_fixture: None,
        failure_workspace: None,
        flake_redispatch: false,
        target_run_limit_secs: None,
        target_recheck_secs: None,
    };

    let summary = run_until_budget(
        &store,
        &opts,
        None,
        None,
        RunBudgetConfig {
            budget: Duration::from_millis(2000),
            poll_interval: Duration::from_millis(40),
        },
        || {
            let host_path = host_path.clone();
            async move {
                coalesce_runner::state_store::load_host_file(&host_path)
                    .map_err(RunLoopError::State)
            }
        },
    )
    .await
    .expect("loop");

    assert!(
        summary.ticks >= 2,
        "expected multiple ticks, got {:?}",
        summary
    );
}
