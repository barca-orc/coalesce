use coalesce_engine::reconcile::{HostArmedPullRequest, HostReconcileView};
use coalesce_engine::{BatchId, CiFailureKind, PullRequestId, Revision};
use coalesce_runner::run_loop::{run_tick, RunOptions};
use coalesce_runner::state_store::StateStore;
use coalesce_runner::write_mode::RunWriteMode;
use std::path::PathBuf;

#[test]
fn run_tick_cold_start_persists_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    let host = HostReconcileView {
        branch_tip: Revision("tip0".into()),
        armed_pull_requests: vec![HostArmedPullRequest {
            pr: PullRequestId(99),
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
    let out = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run_tick(
            &store,
            &host,
            &RunOptions {
                write_mode: RunWriteMode::DryRun,
                failure_fixture: None,
                failure_workspace: None,
                flake_redispatch: true,
                target_run_limit_secs: None,
                target_recheck_secs: None,
            },
            None,
            None,
        ))
        .unwrap();
    let _ = out.command_count;
    let snap = store.load_snapshot().unwrap().expect("snapshot written");
    assert_eq!(snap.queue.len(), 1);
}

#[test]
fn failure_fixture_produces_decision_on_ci_failed_reconcile() {
    use coalesce_engine::reconcile::HostBatchRun;
    use coalesce_engine::{Engine, EngineConfig, EngineEvent};

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/batch-blame-cases/cases/02-manifest-missing-entry");

    let mut engine = Engine::new(EngineConfig::default());
    for pr in [201u64, 202, 203] {
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(pr),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
    }
    engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("r".into()),
        })
        .unwrap();
    store
        .save_snapshot(engine.snapshot())
        .expect("seed snapshot");

    let host = HostReconcileView {
        branch_tip: engine.snapshot().target_head_revision.clone(),
        armed_pull_requests: vec![],
        batch_runs: vec![HostBatchRun {
            batch: BatchId(0),
            pull_requests: vec![PullRequestId(201), PullRequestId(202), PullRequestId(203)],
            revision: Some(Revision("r".into())),
            suite: coalesce_engine::reconcile::HostSuiteState::Failed {
                reason: "tests failed".into(),
                kind: CiFailureKind::Unknown,
            },
            depot_run_id: None,
            observe_external_prs: false,
        }],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    let out = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run_tick(
            &store,
            &host,
            &RunOptions {
                write_mode: RunWriteMode::DryRun,
                failure_fixture: Some(fixture.as_path()),
                failure_workspace: None,
                flake_redispatch: true,
                target_run_limit_secs: None,
                target_recheck_secs: None,
            },
            None,
            None,
        ))
        .unwrap();
    assert_eq!(out.decisions.len(), 1);
    assert!(
        out.decisions[0].reject.is_empty() && out.decisions[0].land.is_empty(),
        "fixture 02 has no solo-on-tip isolation run; engine must defer not reject: {:?}",
        out.decisions[0]
    );
}
