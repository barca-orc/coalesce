//! Live dispatch through [`MemoryConnector`] (shadow-run #14).

use coalesce_connectors::MemoryConnector;
use coalesce_effects::CiStatus;
use coalesce_engine::{
    BatchId, BatchStatus, Engine, EngineConfig, EngineEvent, PullRequestId, Revision,
};
use coalesce_runner::command_exec::drain_memory_command_queue;
use coalesce_runner::run_loop::RunOptions;
use coalesce_runner::state_store::StateStore;
use coalesce_runner::write_mode::RunWriteMode;

#[tokio::test]
async fn memory_connector_drains_start_batch_through_passed_ci() {
    let memory = MemoryConnector::new().with_ci_outcome("memory-run-0", CiStatus::Passed);
    let store = StateStore::new(tempfile::tempdir().unwrap().path());
    let mut engine = Engine::new(EngineConfig::default());
    let step = engine
        .step(EngineEvent::Enqueue {
            pr: PullRequestId(42),
            priority: 0,
            integration_deferred: false,
            prerequisites_met: true,
            depends_on: vec![],
            lane: String::new(),
            arm_generation: 0,
            max_batch_size_override: None,
        })
        .unwrap();
    let opts = RunOptions {
        write_mode: RunWriteMode::Live,
        failure_fixture: None,
        failure_workspace: None,
        flake_redispatch: true,
        target_run_limit_secs: None,
        target_recheck_secs: None,
    };
    let mut pending = step.commands;
    let step2 = engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("rev0".into()),
        })
        .unwrap();
    pending.extend(step2.commands);
    let n = drain_memory_command_queue(&mut engine, &store, &memory, &opts, pending)
        .await
        .expect("drain");
    assert!(n >= 1, "expected RunCi dispatch, got {n}");
    assert!(
        engine
            .snapshot()
            .batches
            .iter()
            .any(|b| matches!(b.status, BatchStatus::Passed { .. })),
        "batch should reach Passed after memory CI"
    );
    let journal = store.read_journal().unwrap();
    assert!(journal.iter().any(|l| l.kind == "ci_run_started"));
}

#[tokio::test]
async fn mid_bisect_checkpoint_dispatches_run_ci_via_memory() {
    let mut engine = Engine::new(EngineConfig {
        max_batch_size: 2,
        ..EngineConfig::default()
    });
    for pr in [1u64, 2] {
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
    let step = engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("mid".into()),
        })
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    store.save_snapshot(engine.snapshot()).unwrap();

    let memory = MemoryConnector::new().with_ci_outcome("memory-run-0", CiStatus::Passed);
    let opts = RunOptions {
        write_mode: RunWriteMode::Live,
        failure_fixture: None,
        failure_workspace: None,
        flake_redispatch: true,
        target_run_limit_secs: None,
        target_recheck_secs: None,
    };
    drain_memory_command_queue(&mut engine, &store, &memory, &opts, step.commands)
        .await
        .expect("memory RunCi");
    store.save_snapshot(engine.snapshot()).unwrap();

    let snap = store.load_snapshot().unwrap().expect("checkpoint");
    assert!(snap
        .batches
        .iter()
        .any(|b| matches!(b.status, BatchStatus::Passed { .. })));
}
