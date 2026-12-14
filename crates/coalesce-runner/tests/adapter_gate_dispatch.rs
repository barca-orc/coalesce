//! Runner enforces A14 land-before-tree when draining commands.

use coalesce_connectors::MemoryConnector;
use coalesce_engine::{
    BatchId, Engine, EngineCommand, EngineConfig, EngineEvent, PullRequestId, Revision,
};
use coalesce_runner::command_exec::drain_memory_command_queue;
use coalesce_runner::run_loop::RunOptions;
use coalesce_runner::state_store::StateStore;
use coalesce_runner::write_mode::RunWriteMode;

#[tokio::test]
async fn start_batch_deferred_until_merge_ack() {
    let mut engine = Engine::new(EngineConfig {
        max_batch_size: 1,
        ..EngineConfig::default()
    });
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
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("a".into()),
        })
        .unwrap();
    engine
        .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
        .unwrap();
    assert!(!engine.snapshot().land_merge_pending.is_empty());

    let blocked = EngineCommand::StartBatch {
        batch: BatchId(2),
        pull_requests: vec![PullRequestId(9)],
        base_revision: engine.snapshot().target_head_revision.clone(),
    };

    let store = StateStore::new(tempfile::tempdir().unwrap().path());
    let memory = MemoryConnector::new();
    let opts = RunOptions {
        write_mode: RunWriteMode::Live,
        failure_fixture: None,
        failure_workspace: None,
        flake_redispatch: true,
        target_run_limit_secs: None,
        target_recheck_secs: None,
    };
    let n = drain_memory_command_queue(&mut engine, &store, &memory, &opts, vec![blocked.clone()])
        .await
        .expect("drain");
    assert_eq!(n, 0);
    assert!(store
        .read_journal()
        .unwrap()
        .iter()
        .any(|l| l.kind == "adapter_deferred_land_before_tree"));

    engine
        .step(EngineEvent::MergeSucceeded {
            pr: PullRequestId(1),
        })
        .unwrap();
    assert!(engine.snapshot().land_merge_pending.is_empty());

    let n2 = drain_memory_command_queue(&mut engine, &store, &memory, &opts, vec![blocked])
        .await
        .expect("drain after ack");
    assert_eq!(n2, 1);
}
