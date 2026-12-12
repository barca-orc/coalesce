use crate::depot::config::DepotConfig;
use coalesce_effects::EffectsError;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;

const API_VERSION: &str = "application/vnd.github+json";

#[derive(Clone)]
pub struct DepotWorkflowClient {
    http: Client,
    config: DepotConfig,
    token: String,
}

impl DepotWorkflowClient {
    pub fn new(config: DepotConfig) -> Result<Self, EffectsError> {
        let token = config
            .token
            .clone()
            .or_else(|| std::env::var("GITHUB_TOKEN").ok())
            .or_else(|| std::env::var("DEPOT_TOKEN").ok())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                EffectsError::Ci(
                    "Depot workflow dispatch needs GITHUB_TOKEN or DEPOT_TOKEN".into(),
                )
            })?;
        Ok(Self {
            http: Client::new(),
            config,
            token,
        })
    }

    fn api_url(&self, path: &str) -> String {
        format!(
            "{}/repos/{}/{}{}",
            self.config.api_base.trim_end_matches('/'),
            self.config.owner,
            self.config.repo,
            path
        )
    }

    async fn post_empty(&self, path: &str, body: serde_json::Value) -> Result<(), EffectsError> {
        let res = self
            .http
            .post(self.api_url(path))
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-depot-connector")
            .json(&body)
            .send()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if !res.status().is_success() {
            return Err(EffectsError::Ci(format!(
                "workflow POST {}: {}",
                path,
                res.status()
            )));
        }
        Ok(())
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
    ) -> Result<T, EffectsError> {
        let res = self
            .http
            .get(self.api_url(path))
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-depot-connector")
            .send()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if !res.status().is_success() {
            return Err(EffectsError::Ci(format!(
                "workflow GET {}: {}",
                path,
                res.status()
            )));
        }
        res.json()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))
    }

    pub async fn dispatch_pr_checks(
        &self,
        git_ref: &str,
        batch_id: u32,
    ) -> Result<(), EffectsError> {
        let workflow = &self.config.workflow_file;
        let path = format!("/actions/workflows/{workflow}/dispatches");
        self.post_empty(
            &path,
            json!({
                "ref": git_ref,
                "inputs": {
                    "batch_id": batch_id.to_string(),
                    "depot_project": self.config.project_id,
                }
            }),
        )
        .await
    }

    pub async fn find_latest_run_id_for_ref(&self, git_ref: &str) -> Result<u64, EffectsError> {
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<RunRow>,
        }
        #[derive(Deserialize)]
        struct RunRow {
            id: u64,
            head_branch: Option<String>,
        }
        let path = format!("/actions/runs?branch={git_ref}&per_page=5");
        let page: Runs = self.get_json(&path).await?;
        page.workflow_runs
            .into_iter()
            .find(|r| r.head_branch.as_deref() == Some(git_ref))
            .map(|r| r.id)
            .ok_or_else(|| EffectsError::Ci(format!("no workflow run for ref {git_ref}")))
    }

    pub async fn run_status(&self, run_id: u64) -> Result<RunSnapshot, EffectsError> {
        #[derive(Deserialize)]
        struct Run {
            status: String,
            conclusion: Option<String>,
        }
        let run: Run = self.get_json(&format!("/actions/runs/{run_id}")).await?;
        Ok(RunSnapshot {
            status: run.status,
            conclusion: run.conclusion,
        })
    }

    pub async fn job_results(&self, run_id: u64) -> Result<Vec<JobRow>, EffectsError> {
        #[derive(Deserialize)]
        struct Jobs {
            jobs: Vec<JobRow>,
        }
        let page: Jobs = self.get_json(&format!("/actions/runs/{run_id}/jobs")).await?;
        Ok(page.jobs)
    }

    pub async fn cancel_run(&self, run_id: u64) -> Result<(), EffectsError> {
        let path = format!("/actions/runs/{run_id}/cancel");
        self.post_empty(&path, json!({})).await
    }

    pub async fn download_run_log(&self, run_id: u64) -> Result<String, EffectsError> {
        let res = self
            .http
            .get(self.api_url(&format!("/actions/runs/{run_id}/logs")))
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-depot-connector")
            .send()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if !res.status().is_success() {
            return Err(EffectsError::Ci(format!(
                "workflow logs: {}",
                res.status()
            )));
        }
        res.text()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))
    }
}

#[derive(Clone, Debug)]
pub struct RunSnapshot {
    pub status: String,
    pub conclusion: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobRow {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

pub fn ci_run_id(run_id: u64) -> String {
    format!("gh-actions-{run_id}")
}

pub fn parse_ci_run_id(run: &str) -> Option<u64> {
    run.strip_prefix("gh-actions-")?.parse().ok()
}