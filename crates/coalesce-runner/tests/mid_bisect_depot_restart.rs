//! Restart mid-bisect: snapshot + reconcile from host with Depot run id (wiremock).

use coalesce_connectors::{
    depot_batch_runs_for_snapshot, DepotConfig, DepotConnector, GitHubConfig, GitHubConnector,
    ObserveBatchRefMode,
};
use coalesce_engine::reconcile::{
    apply_reconcile_plan, reconcile_to_events, HostBatchRun, HostSuiteState,
};
use coalesce_engine::{
    BatchId, BatchStatus, Engine, EngineConfig, EngineEvent, PullRequestId, Revision,
};
use coalesce_runner::state_store::StateStore;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn checkpoint_restart_applies_depot_failed_suite() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/ListRuns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "runs": [{
                "runId": "run_live_0",
                "repo": "acme/api",
                "ref": "refs/heads/coalesce/batch-0",
                "sha": "midrev",
                "status": "finished"
            }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/GetRunStatus"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "failed",
            "workflows": [{ "jobs": [{ "jobId": "j1", "status": "failed" }] }]
        })))
        .mount(&server)
        .await;

    let mut depot_cfg = DepotConfig::new("proj", "acme", "api").with_token("tok");
    depot_cfg.api_base = server.uri();
    let depot = DepotConnector::new(depot_cfg).expect("depot");

    let mut engine = Engine::new(EngineConfig::default());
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
            revision: Revision("midrev".into()),
        })
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path());
    store.save_snapshot(engine.snapshot()).unwrap();

    let snap = store.load_snapshot().unwrap().expect("snap");
    let mut restarted = Engine::from_snapshot(snap);
    let github =
        GitHubConnector::new(GitHubConfig::new("acme", "api").with_token("tok")).expect("gh");
    let scored = std::collections::BTreeSet::new();
    let runs = depot_batch_runs_for_snapshot(
        restarted.snapshot(),
        "coalesce/batch-",
        &[],
        &depot,
        ObserveBatchRefMode::ExactBatchId,
        &github,
        &scored,
    )
    .await
    .expect("depot runs");
    assert_eq!(runs.len(), 1);
    assert!(matches!(runs[0].suite, HostSuiteState::Failed { .. }));

    let host = coalesce_engine::reconcile::HostReconcileView {
        branch_tip: restarted.snapshot().target_head_revision.clone(),
        armed_pull_requests: vec![],
        batch_runs: vec![HostBatchRun {
            batch: BatchId(0),
            pull_requests: vec![PullRequestId(1), PullRequestId(2)],
            revision: Some(Revision("midrev".into())),
            suite: runs[0].suite.clone(),
            depot_run_id: runs[0].depot_run_id.clone(),
            observe_external_prs: false,
        }],
        merged_pull_requests: vec![],
        tip_failed_tests: vec![],
    };
    let plan = reconcile_to_events(Some(restarted.snapshot()), &host);
    apply_reconcile_plan(&mut restarted, &plan).expect("reconcile");
    assert!(matches!(
        restarted.snapshot().batches.first().map(|b| &b.status),
        Some(BatchStatus::Failed { .. })
    ));
}
