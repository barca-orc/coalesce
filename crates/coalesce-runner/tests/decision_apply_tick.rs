use coalesce_engine::reconcile::HostReconcileView;
use coalesce_engine::QueueItemStatus;
use coalesce_engine::{Engine, EngineConfig, EngineEvent, PullRequestId, Revision};
use coalesce_runner::run_loop::{run_tick, RunOptions};
use coalesce_runner::state_store::{JournalLine, StateStore};
use coalesce_runner::write_mode::RunWriteMode;

/// Journaled `batch_outcome_decision` is applied at the **start** of the next `coalesce run` tick.
#[test]
fn decision_from_journal_applies_on_following_tick() {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());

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
    store.save_snapshot(engine.snapshot()).unwrap();
    store
        .append_journal(&JournalLine {
            kind: "batch_outcome_decision".into(),
            detail: serde_json::json!({
                "batch": 0,
                "reject": [202],
                "land": [201, 203],
                "retry": false,
            }),
        })
        .unwrap();

    let host = HostReconcileView {
        branch_tip: Revision("tip0".into()),
        armed_pull_requests: vec![],
        batch_runs: vec![],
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

    let snap = store.load_snapshot().unwrap().expect("snapshot");
    let pr202 = snap.queue.iter().find(|q| q.pr.0 == 202);
    assert!(
        pr202.is_some_and(|q| matches!(q.status, QueueItemStatus::Evicted { .. })),
        "rejected PR 202 should be evicted after decision apply, got {:?}",
        pr202.map(|q| &q.status)
    );
    assert!(snap.queue.iter().any(|q| q.pr.0 == 201));
    let journal = store.read_journal().unwrap();
    assert!(
        journal.iter().any(|l| l.kind == "decision_applied"),
        "expected decision_applied journal line"
    );
}
