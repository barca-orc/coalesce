//! Tier-B host loop: persist snapshot, drain `LandTestedRevision`, ack `MergeSucceeded`.

use coalesce_engine::host_runtime::HostRuntime;
use coalesce_engine::{
    BatchId, Engine, EngineCommand, EngineConfig, EngineEvent, EngineSnapshot, PullRequestId,
    Revision,
};

fn round_trip(snap: &EngineSnapshot) -> EngineSnapshot {
    serde_json::from_str(&serde_json::to_string(snap).expect("serialize")).expect("deserialize")
}

fn enqueue(pr: u64, engine: &mut Engine) {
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

#[test]
fn host_restart_replays_land_acks_after_snapshot() {
    let mut cfg = EngineConfig::default();
    cfg.max_batch_size = 2;
    let mut engine = Engine::new(cfg);
    enqueue(1, &mut engine);
    enqueue(2, &mut engine);
    engine
        .step(EngineEvent::FormationDeadlineElapsed {
            force_partial: true,
        })
        .unwrap();
    engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("t12".into()),
        })
        .unwrap();
    let pass = engine
        .step(EngineEvent::BatchCiPassed {
            batch: BatchId(0),
        })
        .unwrap();
    assert!(!pass.snapshot.land_merge_pending.is_empty());

    let snap = round_trip(engine.snapshot());
    let mut restarted = HostRuntime::from_snapshot(snap.clone());
    let mut continuous = HostRuntime::from_snapshot(snap);
    assert_eq!(restarted.land_merge_pending(), continuous.land_merge_pending());
    restarted.drain_land_merge_acks().unwrap();
    continuous.drain_land_merge_acks().unwrap();
    assert!(restarted.may_start_speculative_tree());
    assert_eq!(
        serde_json::to_string(restarted.snapshot()).unwrap(),
        serde_json::to_string(continuous.snapshot()).unwrap()
    );
}

#[test]
fn host_adapter_defers_start_batch_while_land_merge_pending() {
    let mut cfg = EngineConfig::default();
    cfg.max_batch_size = 1;
    let mut host = HostRuntime::new(Engine::new(cfg));
    host.step(EngineEvent::Enqueue {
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
    host.step(EngineEvent::BatchRevisionReady {
        batch: BatchId(0),
        revision: Revision("a".into()),
    })
    .unwrap();
    host.step(EngineEvent::BatchCiPassed {
        batch: BatchId(0),
    })
    .unwrap();
    assert!(!host.land_merge_pending().is_empty());
    assert!(!host.may_start_speculative_tree());
    let cmds = vec![EngineCommand::StartBatch {
        batch: BatchId(2),
        pull_requests: vec![PullRequestId(9)],
    }];
    assert!(HostRuntime::pending_commands_require_land_before_formation(
        &cmds, &host,
    ));
}