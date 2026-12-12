//! Snapshot serialization and event-log replay (durable engine state).

use coalesce_engine::{
    BatchId, Engine, EngineConfig, EngineEvent, EngineSnapshot, PullRequestId, QueueItemStatus,
    Revision,
};

fn solo_happy_path_events() -> Vec<EngineEvent> {
    vec![
        EngineEvent::Enqueue {
            pr: PullRequestId(1),
            priority: 0,
            integration_deferred: false,
            prerequisites_met: true,
            depends_on: vec![],
            lane: String::new(),
            arm_generation: 0,
            max_batch_size_override: None,
        },
        EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("develop+pr1".into()),
        },
        EngineEvent::BatchCiPassed { batch: BatchId(0) },
        EngineEvent::MergeSucceeded {
            pr: PullRequestId(1),
        },
    ]
}

#[test]
fn snapshot_json_round_trip_preserves_state() {
    let mut engine = Engine::new(EngineConfig::default());
    for event in solo_happy_path_events().iter().take(2) {
        engine.step(event.clone()).unwrap();
    }
    let json = serde_json::to_string(engine.snapshot()).expect("serialize snapshot");
    let restored: EngineSnapshot = serde_json::from_str(&json).expect("deserialize snapshot");
    let replay = Engine::from_snapshot(restored);
    assert_eq!(replay.snapshot().queue.len(), engine.snapshot().queue.len());
    assert_eq!(
        replay.snapshot().batches.len(),
        engine.snapshot().batches.len()
    );
}

#[test]
fn replay_from_snapshot_matches_continuous_event_log() {
    let events = solo_happy_path_events();
    let checkpoint = 1usize;

    let mut continuous = Engine::new(EngineConfig::default());
    let mut from_checkpoint = Engine::new(EngineConfig::default());

    for (idx, event) in events.iter().enumerate() {
        continuous.step(event.clone()).unwrap();
        if idx == checkpoint {
            let json = serde_json::to_string(continuous.snapshot()).unwrap();
            let snap: EngineSnapshot = serde_json::from_str(&json).unwrap();
            from_checkpoint = Engine::from_snapshot(snap);
        }
        if idx > checkpoint {
            from_checkpoint.step(event.clone()).unwrap();
        }
    }

    let a = continuous.snapshot();
    let b = from_checkpoint.snapshot();
    assert_eq!(a.queue.len(), b.queue.len());
    assert_eq!(a.batches.len(), b.batches.len());
    assert_eq!(
        a.queue[0].status, b.queue[0].status,
        "queue status must match after replay"
    );
    assert!(matches!(a.queue[0].status, QueueItemStatus::Merged));
}

#[test]
fn base_branch_red_fixture_replay_checkpoint() {
    let mut engine = Engine::new(EngineConfig {
        max_batch_size: 2,
        max_parallel_batches: 1,
        ..EngineConfig::default()
    });
    let enq = |pr: u64| EngineEvent::Enqueue {
        pr: PullRequestId(pr),
        priority: 0,
        integration_deferred: false,
        prerequisites_met: true,
        depends_on: vec![],
        lane: String::new(),
        arm_generation: 0,
        max_batch_size_override: None,
    };
    for ev in [enq(1), enq(2)] {
        engine.step(ev).unwrap();
    }
    engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("red".into()),
        })
        .unwrap();
    let json = serde_json::to_string(engine.snapshot()).unwrap();
    let mut restored = Engine::from_snapshot(serde_json::from_str(&json).unwrap());
    restored
        .step(EngineEvent::TargetBranchHealth { red: true })
        .unwrap();
    restored
        .step(EngineEvent::BatchCiFailed {
            batch: BatchId(0),
            reason: "main red".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
            culprit_belief: None,
            failure_evidence: None,
        })
        .unwrap();
    assert!(restored.snapshot().target_branch_red);
    assert!(restored.snapshot().queue_halted);
    assert!(!matches!(
        restored.snapshot().queue[0].status,
        QueueItemStatus::Evicted { .. }
    ));
}
