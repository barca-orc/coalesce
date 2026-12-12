use coalesce_connectors::{DepotConfig, DepotConnector};
use coalesce_effects::{CiLogPort, CiPort, CiRunId, CiStatus};
use coalesce_engine::{BatchId, Revision};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn depot_dispatches_depot_ci_and_polls_run() {
    let server = MockServer::start().await;
    let mut cfg = DepotConfig::new("proj_test", "acme", "queue").with_token("depot-tok");
    cfg.api_base = server.uri();
    cfg.workflow_path = ".depot/workflows/pr-checks.yml".into();

    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
        .and(body_json(serde_json::json!({
            "repo": "acme/queue",
            "workflow": ".depot/workflows/pr-checks.yml",
            "ref": "coalesce/batch-1",
            "inputs": { "batch_id": "1", "depot_project": "proj_test" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "orgId": "org_1",
            "runId": "run_9001"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/GetRunStatus"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "runId": "run_9001",
            "status": "finished",
            "workflows": [{
                "jobs": [
                    { "jobId": "job_1", "jobKey": "pytest", "jobDisplayName": "pytest", "status": "finished" }
                ]
            }]
        })))
        .mount(&server)
        .await;

    let depot = DepotConnector::new(cfg).expect("depot");
    let run = depot
        .trigger_batch(BatchId(1), Revision("coalesce/batch-1".into()))
        .await
        .expect("trigger");
    assert_eq!(run.0, "depot-run-run_9001");
    assert_eq!(
        depot.poll_until_complete(&run).await.expect("poll"),
        CiStatus::Passed
    );
    let jobs = depot.per_job_results(&run).await.expect("jobs");
    assert_eq!(jobs[0].job_key, "pytest");
}

#[tokio::test]
async fn depot_cancels_run_and_fetches_job_logs() {
    let server = MockServer::start().await;
    let mut cfg = DepotConfig::new("proj_test", "acme", "queue").with_token("depot-tok");
    cfg.api_base = server.uri();

    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/CancelRun"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/GetRunStatus"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "failed",
            "workflows": [{ "jobs": [
                { "jobId": "job_42", "jobKey": "pytest", "jobDisplayName": "pytest", "status": "failed" }
            ]}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/depot.ci.v1.CIService/GetJobAttemptLogs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "lines": [{ "body": "FAILED tests/foo.py" }],
            "hasMore": false
        })))
        .mount(&server)
        .await;

    let depot = DepotConnector::new(cfg).expect("depot");
    let run = CiRunId("depot-run-run_42".into());
    depot.cancel_run(&run).await.expect("cancel");
    let log = depot.fetch_run_log(&run).await.expect("log");
    assert!(log.text.contains("FAILED"));
}
