use coalesce_connectors::{GitHubConfig, GitHubConnector};
use coalesce_effects::{NotifyPort, VcsPort};
use coalesce_engine::{BatchId, PullRequestId, Revision};
use wiremock::matchers::body_partial_json;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn test_config(base: String) -> GitHubConfig {
    GitHubConfig {
        api_base: base,
        owner: "acme".into(),
        repo: "queue".into(),
        armed_label: Some("merge-queue".into()),
        token: Some("test-token".into()),
        ..GitHubConfig::new("acme", "queue")
    }
}

#[tokio::test]
async fn github_reads_target_tip_and_pr_head() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": { "sha": "abc123" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "head": { "sha": "deadbeef" }
        })))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(test_config(server.uri())).expect("connector");
    assert_eq!(
        gh.target_branch_tip().await.unwrap(),
        Revision("abc123".into())
    );
    let head = gh
        .fetch_pull_request_head(PullRequestId(42))
        .await
        .expect("head");
    assert_eq!(head.revision.0, "deadbeef");
}

#[tokio::test]
async fn github_lists_labeled_armed_prs() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_regex(r"/repos/acme/queue/pulls(\?.*)?$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "number": 7,
                "draft": false,
                "mergeable_state": "clean",
                "labels": [{ "name": "merge-queue" }],
                "base": { "ref": "main" }
            },
            {
                "number": 8,
                "draft": false,
                "mergeable_state": "clean",
                "labels": [{ "name": "other" }],
                "base": { "ref": "main" }
            }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "head": { "sha": "sha7" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/commits/sha7/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "state": "success"
        })))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(test_config(server.uri())).expect("connector");
    let armed = gh.list_armed_pull_requests().await.expect("list");
    assert_eq!(armed.len(), 1);
    assert_eq!(armed[0].armed.pr, PullRequestId(7));
    assert!(armed[0].checks_green);
}

#[tokio::test]
async fn github_creates_batch_ref_and_posts_reject_comment() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/git/refs"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "head": { "sha": "pr5head" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/merges"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "sha": "mergedtip"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/issues/5/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": 1 })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/queue/pulls/5/merge"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(test_config(server.uri())).expect("connector");
    let rev = gh
        .create_speculative_merge(coalesce_effects::MergeRefSpec {
            batch: BatchId(2),
            pull_requests: vec![PullRequestId(5)],
            base_revision: Revision("base00".into()),
        })
        .await
        .expect("create ref");
    assert_eq!(rev.0, "mergedtip");
    gh.queue_evicted(PullRequestId(5), "tests red")
        .await
        .expect("comment");
}

#[tokio::test]
async fn github_merge_includes_tested_sha() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "number": 9,
            "head": { "sha": "testedsha" },
            "base": { "ref": "develop" },
            "merged": false,
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/queue/pulls/9/merge"))
        .and(body_partial_json(serde_json::json!({
            "merge_method": "squash",
            "sha": "testedsha"
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "merged": true })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/queue/statuses/testedsha"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": 1 })))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(test_config(server.uri())).expect("connector");
    gh.merge_pull_request(PullRequestId(9), Some(&Revision("testedsha".into())))
        .await
        .expect("merge");
}

#[tokio::test]
async fn github_lists_auto_merge_armed_prs() {
    let server = MockServer::start().await;
    let mut cfg = test_config(server.uri());
    cfg.armed_label = None;
    cfg.armed_auto_merge = true;

    Mock::given(method("GET"))
        .and(path_regex(r"/repos/acme/queue/pulls(\?.*)?$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {
                "number": 12,
                "draft": false,
                "mergeable_state": "clean",
                "labels": [],
                "base": { "ref": "main" },
                "auto_merge": { "enabled_by": { "login": "bot" } }
            },
            {
                "number": 13,
                "draft": false,
                "mergeable_state": "clean",
                "labels": [],
                "base": { "ref": "main" },
                "auto_merge": null
            }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/12"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "head": { "sha": "sha12" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/commits/sha12/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "state": "success"
        })))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(cfg).expect("connector");
    let armed = gh.list_armed_pull_requests().await.expect("list");
    assert_eq!(armed.len(), 1);
    assert_eq!(armed[0].armed.pr, PullRequestId(12));
}

#[tokio::test]
async fn github_detects_merged_pull_for_land_ack() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/queue/pulls/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "merged": true,
            "base": { "ref": "main" }
        })))
        .mount(&server)
        .await;

    let gh = GitHubConnector::new(test_config(server.uri())).expect("connector");
    let mut snap = coalesce_engine::Engine::new(coalesce_engine::EngineConfig::default())
        .snapshot()
        .clone();
    snap.land_merge_pending = vec![PullRequestId(77)];
    let merged = gh
        .merged_pull_requests_for_snapshot(&snap)
        .await
        .expect("merged list");
    assert_eq!(merged, vec![PullRequestId(77)]);
}
