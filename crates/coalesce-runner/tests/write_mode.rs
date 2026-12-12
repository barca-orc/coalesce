use coalesce_engine::{BatchId, EngineCommand, Revision};
use coalesce_runner::write_mode::RunWriteMode;

#[test]
fn shadow_simulate_dispatches_ci_not_land() {
    let mode = RunWriteMode::ShadowSimulate;
    assert!(mode.may_dispatch(&EngineCommand::RunCi {
        batch: BatchId(0),
        revision: Revision("r".into()),
    }));
    assert!(!mode.may_dispatch(&EngineCommand::LandTestedRevision {
        batch: BatchId(0),
        revision: Revision("r".into()),
        pull_requests: vec![],
    }));
}

#[test]
fn shadow_observe_dispatches_nothing() {
    let mode = RunWriteMode::ShadowObserve;
    assert!(!mode.may_dispatch(&EngineCommand::RunCi {
        batch: BatchId(0),
        revision: Revision("r".into()),
    }));
}

#[test]
fn shadow_wins_when_dry_run_defaults_true() {
    assert_eq!(
        RunWriteMode::from_flags(true, true, false),
        RunWriteMode::ShadowObserve
    );
    assert_eq!(
        RunWriteMode::from_flags(true, false, true),
        RunWriteMode::ShadowSimulate
    );
    assert_eq!(
        RunWriteMode::from_flags(false, false, false),
        RunWriteMode::Live
    );
}
