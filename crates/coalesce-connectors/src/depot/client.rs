use crate::depot::config::DepotConfig;
use coalesce_effects::EffectsError;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

const CONNECT_VERSION: &str = "1";

#[derive(Clone)]
pub struct DepotCiClient {
    http: Client,
    config: DepotConfig,
    token: String,
}

impl DepotCiClient {
    pub fn new(config: DepotConfig) -> Result<Self, EffectsError> {
        let token = config
            .token
            .clone()
            .or_else(|| std::env::var("DEPOT_TOKEN").ok())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                EffectsError::Ci(
                    "Depot CI needs DEPOT_TOKEN (organization token) in config or env".into(),
                )
            })?;
        let http = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        Ok(Self {
            http,
            config,
            token,
        })
    }

    pub fn config(&self) -> &DepotConfig {
        &self.config
    }

    fn rpc_url(&self, method: &str) -> String {
        format!(
            "{}/depot.ci.v1.CIService/{}",
            self.config.api_base.trim_end_matches('/'),
            method
        )
    }

    async fn post_rpc<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        body: serde_json::Value,
    ) -> Result<T, EffectsError> {
        let mut last_err = None;
        for attempt in 0..4 {
            let res = self
                .http
                .post(self.rpc_url(method))
                .header(AUTHORIZATION, format!("Bearer {}", self.token))
                .header(CONTENT_TYPE, "application/json")
                .header("Connect-Protocol-Version", CONNECT_VERSION)
                .json(&body.clone())
                .send()
                .await
                .map_err(|e| EffectsError::Ci(e.to_string()));
            let res = match res {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 3 {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            200 * (attempt as u64 + 1),
                        ))
                        .await;
                    }
                    continue;
                }
            };
            if res.status().is_success() {
                return res
                    .json()
                    .await
                    .map_err(|e| EffectsError::Ci(e.to_string()));
            }
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            let err = EffectsError::Ci(format!("Depot {method}: {status} {text}"));
            let retryable = status.as_u16() == 429
                || status.as_u16() == 502
                || status.as_u16() == 503
                || status.as_u16() == 504;
            if retryable && attempt < 3 {
                tokio::time::sleep(std::time::Duration::from_millis(500 * (attempt as u64 + 1)))
                    .await;
                last_err = Some(err);
                continue;
            }
            return Err(err);
        }
        Err(last_err.unwrap_or_else(|| EffectsError::Ci("Depot request failed".into())))
    }

    pub async fn dispatch_workflow(
        &self,
        git_ref: &str,
        batch_id: u32,
    ) -> Result<String, EffectsError> {
        self.dispatch_workflow_with_inputs(git_ref, batch_id, &self.config.workflow_path, None)
            .await
    }

    pub async fn dispatch_workflow_with_inputs(
        &self,
        git_ref: &str,
        batch_id: u32,
        workflow: &str,
        order: Option<&str>,
    ) -> Result<String, EffectsError> {
        let mut inputs: BTreeMap<String, String> = BTreeMap::new();
        inputs.insert("batch_id".into(), batch_id.to_string());
        inputs.insert("depot_project".into(), self.config.project_id.clone());
        if let Some(order) = order {
            inputs.insert("coalesce_test_order".into(), order.into());
        }
        #[derive(Deserialize)]
        struct Dispatched {
            #[serde(rename = "runId")]
            run_id: String,
        }
        let out: Dispatched = self
            .post_rpc(
                "DispatchWorkflow",
                json!({
                    "repo": self.config.repo_slug(),
                    "workflow": workflow,
                    "ref": git_ref,
                    "inputs": inputs,
                }),
            )
            .await?;
        Ok(out.run_id)
    }

    pub async fn run_status(&self, run_id: &str) -> Result<RunStatusResponse, EffectsError> {
        self.post_rpc("GetRunStatus", json!({ "runId": run_id }))
            .await
    }

    pub async fn list_runs(
        &self,
        repo: &str,
        sha_prefix: Option<&str>,
        statuses: &[&str],
    ) -> Result<ListRunsResponse, EffectsError> {
        let mut body = json!({
            "repo": repo,
            "pageSize": 50,
            "status": statuses,
        });
        if let Some(sha) = sha_prefix.filter(|s| !s.is_empty()) {
            body["sha"] = json!(sha);
        }
        self.post_rpc("ListRuns", body).await
    }

    pub async fn cancel_run(&self, run_id: &str) -> Result<(), EffectsError> {
        let _: serde_json::Value = self
            .post_rpc("CancelRun", json!({ "runId": run_id }))
            .await?;
        Ok(())
    }

    pub async fn job_attempt_logs(&self, job_id: &str) -> Result<String, EffectsError> {
        #[derive(Deserialize)]
        struct Line {
            body: String,
        }
        #[derive(Deserialize)]
        struct Page {
            lines: Vec<Line>,
            #[serde(rename = "nextPageToken")]
            next_page_token: Option<String>,
            #[serde(rename = "hasMore")]
            has_more: bool,
        }
        let mut token: Option<String> = None;
        let mut out = String::new();
        loop {
            let mut body = json!({ "jobId": job_id, "pageSize": 500 });
            if let Some(t) = &token {
                body["pageToken"] = json!(t);
            }
            let page: Page = self.post_rpc("GetJobAttemptLogs", body).await?;
            for line in page.lines {
                out.push_str(&line.body);
                if !line.body.ends_with('\n') {
                    out.push('\n');
                }
            }
            if page.has_more {
                token = page.next_page_token;
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RunStatusResponse {
    pub status: String,
    #[serde(default)]
    pub workflows: Vec<WorkflowStatus>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WorkflowStatus {
    #[serde(default)]
    pub jobs: Vec<JobStatus>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobStatus {
    #[serde(rename = "jobId")]
    pub job_id: String,
    #[serde(rename = "jobKey", default)]
    pub job_key: String,
    #[serde(rename = "jobDisplayName", default)]
    pub job_display_name: String,
    pub status: String,
}

pub fn ci_run_id(run_id: &str) -> String {
    format!("depot-run-{run_id}")
}

pub fn parse_ci_run_id(run: &str) -> Option<&str> {
    run.strip_prefix("depot-run-")
}

#[derive(Clone, Debug, Deserialize)]
pub struct ListRunsResponse {
    #[serde(default)]
    pub runs: Vec<ListRunsRow>,
    #[serde(rename = "nextPageToken", default)]
    pub next_page_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ListRunsRow {
    #[serde(rename = "runId")]
    pub run_id: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub r#ref: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub status: String,
}

pub fn map_terminal_run_status(resp: &RunStatusResponse) -> Option<Result<(), String>> {
    match resp.status.as_str() {
        "queued" | "running" => None,
        "finished" => Some(Ok(())),
        "cancelled" => Some(Err("cancelled".into())),
        "failed" => Some(Err("failed".into())),
        other => Some(Err(format!("run status: {other}"))),
    }
}
