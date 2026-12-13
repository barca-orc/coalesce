//! Host batch_runs from Depot ListRuns + GetRunStatus (no journal).

use coalesce_connectors::{
    depot_batch_runs_for_snapshot, DepotConfig, DepotConnector, GitHubConfig, GitHubConnector,
    ObserveBatchRefMode,
};
use coalesce_engine::reconcile::HostSuiteState;
use coalesce_engine::{BatchId, Engine, EngineConfig, EngineEvent, PullRequestId, Revision};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn batch_run_suite_from_list_runs_by_batch_branch_ref() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/ListRuns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "runs": [{
                "runId": "run_batch_0",
                "repo": "acme/api",
                "ref": "refs/heads/coalesce/batch-0",
                "sha": "abc123",
                "status": "finished"
            }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/GetRunStatus"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "finished",
            "workflows": [{ "jobs": [{ "jobId": "j1", "status": "finished" }] }]
        })))
        .mount(&server)
        .await;

    let mut depot_cfg = DepotConfig::new("proj", "acme", "api").with_token("tok");
    depot_cfg.api_base = server.uri();
    let depot = DepotConnector::new(depot_cfg).expect("depot");
    let github =
        GitHubConnector::new(GitHubConfig::new("acme", "api").with_token("tok")).expect("gh");

    let mut engine = Engine::new(EngineConfig::default());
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
            revision: Revision("abc123".into()),
        })
        .unwrap();

    let scored = std::collections::BTreeSet::new();
    let runs = depot_batch_runs_for_snapshot(
        engine.snapshot(),
        "coalesce/batch-",
        &[],
        &depot,
        ObserveBatchRefMode::ExactBatchId,
        &github,
        &scored,
    )
    .await
    .expect("batch runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].depot_run_id.as_deref(),
        Some("depot-run-run_batch_0")
    );
    assert_eq!(runs[0].suite, HostSuiteState::Passed);
}

#[tokio::test]
async fn list_runs_does_not_cross_match_batch_id_in_ref() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/ListRuns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "runs": [{
                "runId": "run_batch_12",
                "repo": "acme/api",
                "ref": "refs/heads/coalesce/batch-12",
                "sha": "same_sha_on_both",
                "status": "finished"
            }]
        })))
        .mount(&server)
        .await;

    let mut depot_cfg = DepotConfig::new("proj", "acme", "api").with_token("tok");
    depot_cfg.api_base = server.uri();
    let depot = DepotConnector::new(depot_cfg).expect("depot");
    let github =
        GitHubConnector::new(GitHubConfig::new("acme", "api").with_token("tok")).expect("gh");

    let mut engine = Engine::new(EngineConfig::default());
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
            revision: Revision("same_sha_on_both".into()),
        })
        .unwrap();

    let scored = std::collections::BTreeSet::new();
    let runs = depot_batch_runs_for_snapshot(
        engine.snapshot(),
        "coalesce/batch-",
        &[],
        &depot,
        ObserveBatchRefMode::ExactBatchId,
        &github,
        &scored,
    )
    .await
    .expect("batch runs");
    assert_eq!(runs.len(), 1);
    assert!(runs[0].depot_run_id.is_none());
}
