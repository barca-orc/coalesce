use coalesce_connectors::{DepotConfig, DepotConnector};
use coalesce_effects::{CiLogPort, CiPort, CiRunId, CiStatus};
use coalesce_engine::{BatchId, Revision};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn depot_dispatches_pr_checks_and_polls_jobs() {
    let server = MockServer::start().await;
    let mut cfg = DepotConfig::new("proj_test", "acme", "queue").with_token("tok");
    cfg.api_base = server.uri();

    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/actions/workflows/pr-checks.yml/dispatches"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"/repos/acme/queue/actions/runs(\?.*)?$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "workflow_runs": [{ "id": 9001, "head_branch": "coalesce/batch-1" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/actions/runs/9001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "completed",
            "conclusion": "success"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/actions/runs/9001/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jobs": [
                { "name": "pytest", "status": "completed", "conclusion": "success" }
            ]
        })))
        .mount(&server)
        .await;

    let depot = DepotConnector::new(cfg).expect("depot");
    let run = depot
        .trigger_batch(BatchId(1), Revision("coalesce/batch-1".into()))
        .await
        .expect("trigger");
    assert_eq!(run.0, "gh-actions-9001");
    assert_eq!(
        depot.poll_until_complete(&run).await.expect("poll"),
        CiStatus::Passed
    );
    let jobs = depot.per_job_results(&run).await.expect("jobs");
    assert_eq!(jobs[0].name, "pytest");
}

#[tokio::test]
async fn depot_cancels_run_and_fetches_log() {
    let server = MockServer::start().await;
    let mut cfg = DepotConfig::new("proj_test", "acme", "queue").with_token("tok");
    cfg.api_base = server.uri();

    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/actions/runs/42/cancel"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/actions/runs/42/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string("FAILED tests/foo.py"))
        .mount(&server)
        .await;

    let depot = DepotConnector::new(cfg).expect("depot");
    let run = CiRunId("gh-actions-42".into());
    depot.cancel_run(&run).await.expect("cancel");
    let log = depot.fetch_run_log(&run).await.expect("log");
    assert!(log.text.contains("FAILED"));
}