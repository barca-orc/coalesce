use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
use coalesce_engine::{BatchId, CiFailureKind, EngineEvent, PullRequestId, Revision};
use coalesce_runner::replay::scoreboard_from_store;
use coalesce_runner::run_loop::{run_tick, RunOptions};
use coalesce_runner::state_store::StateStore;
use coalesce_runner::write_mode::RunWriteMode;
use std::path::PathBuf;

#[test]
fn replay_counts_classify_and_decide_journal_lines() {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/batch-blame-cases/cases/08-flake");

    let mut engine = coalesce_engine::Engine::new(coalesce_engine::EngineConfig::default());
    engine
        .step(EngineEvent::Enqueue {
            pr: PullRequestId(801),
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
            pull_requests: vec![PullRequestId(801)],
            revision: Some(Revision("r".into())),
            suite: HostSuiteState::Failed {
                reason: "flake".into(),
                kind: CiFailureKind::Unknown,
            },
            depot_run_id: None,
            observe_external_prs: false,
        }],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    tokio::runtime::Runtime::new()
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

    let board = scoreboard_from_store(&store).unwrap();
    assert!(board.reconcile_plans >= 1);
    assert!(board.failure_classifications >= 1);
    assert_eq!(board.batch_outcome_decisions, 1);
    assert!(board.last_decision.is_some());
    assert!(board
        .last_decision
        .as_ref()
        .and_then(|d| d.get("retry"))
        .and_then(|r| r.as_bool())
        .unwrap_or(false));
}

#[test]
fn shadow_observe_with_fixture_records_batch_outcome() {
    use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
    use coalesce_runner::write_mode::RunWriteMode;

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/batch-blame-cases/cases/08-flake");

    let mut engine = coalesce_engine::Engine::new(coalesce_engine::EngineConfig::default());
    engine
        .step(EngineEvent::Enqueue {
            pr: PullRequestId(801),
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
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("r".into()),
        })
        .unwrap();
    store
        .save_snapshot(engine.snapshot())
        .expect("seed snapshot");

    let host = HostReconcileView {
        branch_tip: coalesce_engine::Revision("base".into()),
        armed_pull_requests: vec![],
        batch_runs: vec![HostBatchRun {
            batch: BatchId(0),
            pull_requests: vec![PullRequestId(801)],
            revision: Some(Revision("r".into())),
            suite: HostSuiteState::Failed {
                reason: "flake".into(),
                kind: CiFailureKind::Unknown,
            },
            depot_run_id: None,
            observe_external_prs: false,
        }],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run_tick(
            &store,
            &host,
            &RunOptions {
                write_mode: RunWriteMode::ShadowObserve,
                failure_fixture: Some(fixture.as_path()),
                failure_workspace: None,
                flake_redispatch: false,
                target_run_limit_secs: None,
                target_recheck_secs: None,
            },
            None,
            None,
        ))
        .unwrap();

    let board = scoreboard_from_store(&store).unwrap();
    assert_eq!(board.batch_outcome_decisions, 1);
}
