//! E2E: checkpoint mid-bisect, restore engine, reconcile failed suite (shadow-run #14).

use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
use coalesce_engine::{
    apply_reconcile_plan, reconcile_to_events, BatchId, Engine, EngineConfig, EngineEvent,
    PullRequestId, Revision,
};
use coalesce_runner::state_store::StateStore;

#[test]
fn snapshot_restart_reconciles_mid_bisect_ci_failure() {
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
    engine
        .step(EngineEvent::BatchRevisionReady {
            batch: BatchId(0),
            revision: Revision("mid".into()),
        })
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    store.save_snapshot(engine.snapshot()).unwrap();

    let snap = store.load_snapshot().unwrap().expect("checkpoint");
    let mut restarted = Engine::from_snapshot(snap);
    let host = HostReconcileView {
        branch_tip: restarted.snapshot().target_head_revision.clone(),
        armed_pull_requests: vec![],
        batch_runs: vec![HostBatchRun {
            batch: BatchId(0),
            pull_requests: vec![PullRequestId(1), PullRequestId(2)],
            revision: Some(Revision("mid".into())),
            suite: HostSuiteState::Failed {
                reason: "bisect path".into(),
                kind: coalesce_engine::CiFailureKind::Unknown,
            },
            depot_run_id: None,
            observe_external_prs: false,
        }],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    let plan = reconcile_to_events(Some(restarted.snapshot()), &host);
    assert!(plan.events.iter().any(|e| matches!(
        e,
        EngineEvent::BatchCiFailed { batch, .. } if batch.0 == 0
    )));
    apply_reconcile_plan(&mut restarted, &plan).expect("reconcile apply");
    assert!(matches!(
        restarted.snapshot().batches.first().map(|b| &b.status),
        Some(coalesce_engine::BatchStatus::Failed { .. })
            | Some(coalesce_engine::BatchStatus::Testing { .. })
    ));
}
