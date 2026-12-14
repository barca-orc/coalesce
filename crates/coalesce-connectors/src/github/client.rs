use crate::github::config::GitHubConfig;
use crate::github::retry;
use coalesce_effects::EffectsError;
use coalesce_engine::Revision;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

const API_VERSION: &str = "application/vnd.github+json";

#[derive(Clone, Debug)]
pub struct ListedPull {
    pub number: u64,
    pub mergeable_state: Option<String>,
    pub body: Option<String>,
}

#[derive(Deserialize)]
pub struct PullFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub patch: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CheckRunRow {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

#[derive(Deserialize)]
pub struct WorkflowJob {
    pub id: u64,
    pub name: String,
    pub conclusion: Option<String>,
}

#[derive(Clone)]
pub struct GitHubClient {
    http: Client,
    config: GitHubConfig,
    token: String,
}

impl GitHubClient {
    pub fn new(config: GitHubConfig) -> Result<Self, EffectsError> {
        let token = config
            .token
            .clone()
            .or_else(|| std::env::var("GITHUB_TOKEN").ok())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                EffectsError::Vcs(
                    "GitHub token missing: set GITHUB_TOKEN or GitHubConfig::token".into(),
                )
            })?;
        let http = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| EffectsError::Vcs(e.to_string()))?;
        Ok(Self {
            http,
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

    fn authed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-connectors")
    }

    pub(crate) async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
    ) -> Result<T, EffectsError> {
        let url = self.api_url(path);
        let res = retry::send_with_retry(|| self.authed(self.http.get(&url)), "GET").await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Err(EffectsError::Vcs(format!("GitHub GET 404: {path}")));
        }
        res.json()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))
    }

    async fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, EffectsError> {
        let url = self.api_url(path);
        let res = retry::send_with_retry(|| self.authed(self.http.post(&url).json(&body)), "POST")
            .await?;
        res.json()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))
    }

    async fn delete(&self, path: &str) -> Result<(), EffectsError> {
        let url = self.api_url(path);
        let res = retry::send_with_retry(|| self.authed(self.http.delete(&url)), "DELETE").await?;
        if res.status() == StatusCode::NOT_FOUND || res.status() == StatusCode::UNPROCESSABLE_ENTITY
        {
            return Ok(());
        }
        Ok(())
    }

    async fn put_empty(&self, path: &str, body: serde_json::Value) -> Result<(), EffectsError> {
        let url = self.api_url(path);
        let _res =
            retry::send_with_retry(|| self.authed(self.http.put(&url).json(&body)), "PUT").await?;
        Ok(())
    }

    async fn post_graphql(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<(), EffectsError> {
        let url = format!("{}/graphql", self.config.api_base.trim_end_matches('/'));
        let body = json!({ "query": query, "variables": variables });
        let res =
            retry::send_with_retry(|| self.authed(self.http.post(&url).json(&body)), "GraphQL")
                .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(EffectsError::Vcs(format!("GitHub GraphQL: {status}")));
        }
        #[derive(Deserialize)]
        struct GraphQlBody {
            errors: Option<Vec<serde_json::Value>>,
        }
        let body: GraphQlBody = res
            .json()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))?;
        if let Some(errors) = &body.errors {
            if !errors.is_empty() {
                return Err(EffectsError::Vcs(format!(
                    "GitHub GraphQL errors: {errors:?}"
                )));
            }
        }
        Ok(())
    }

    pub async fn pull_request_armed(&self, pr: u64) -> Result<bool, EffectsError> {
        Ok(self
            .list_open_pulls()
            .await?
            .iter()
            .any(|row| row.number == pr))
    }

    pub async fn target_branch_tip(&self) -> Result<Revision, EffectsError> {
        #[derive(Deserialize)]
        struct RefObj {
            object: RefTarget,
        }
        #[derive(Deserialize)]
        struct RefTarget {
            sha: String,
        }
        let path = format!("/git/ref/heads/{}", self.config.target_branch);
        let r: RefObj = self.get_json(&path).await?;
        Ok(Revision(r.object.sha))
    }

    pub async fn file_exists_on_target(&self, path: &str) -> Result<bool, EffectsError> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(rename = "type")]
            kind: String,
        }
        let url = self.api_url(&format!("/contents/{path}"));
        let res = retry::send_with_retry(
            || {
                self.authed(
                    self.http
                        .get(&url)
                        .query(&[("ref", &self.config.target_branch)]),
                )
            },
            "GET",
        )
        .await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        res.json::<Entry>()
            .await
            .map(|entry| entry.kind == "file")
            .map_err(|error| EffectsError::Vcs(error.to_string()))
    }

    pub async fn pull_merged_on_target(&self, pr: u64) -> Result<bool, EffectsError> {
        #[derive(Deserialize)]
        struct Pull {
            merged: bool,
            base: Base,
        }
        #[derive(Deserialize)]
        struct Base {
            r#ref: String,
        }
        let pull: Pull = self.get_json(&format!("/pulls/{pr}")).await?;
        Ok(pull.merged && pull.base.r#ref == self.config.target_branch)
    }

    pub async fn pull_head_sha(&self, pr: u64) -> Result<Revision, EffectsError> {
        #[derive(Deserialize)]
        struct Pull {
            head: Head,
        }
        #[derive(Deserialize)]
        struct Head {
            sha: String,
        }
        let pull: Pull = self.get_json(&format!("/pulls/{pr}")).await?;
        Ok(Revision(pull.head.sha))
    }

    pub async fn pull_state_and_head(
        &self,
        pr: u64,
    ) -> Result<(bool, bool, Revision), EffectsError> {
        #[derive(Deserialize)]
        struct Pull {
            #[serde(default)]
            state: String,
            #[serde(default)]
            merged: bool,
            head: Head,
            base: Option<Base>,
        }
        #[derive(Deserialize)]
        struct Head {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Base {
            r#ref: String,
        }
        let pull: Pull = self.get_json(&format!("/pulls/{pr}")).await?;
        let merged_on_target = pull.merged
            && pull
                .base
                .is_some_and(|base| base.r#ref == self.config.target_branch);
        Ok((
            pull.state == "closed",
            merged_on_target,
            Revision(pull.head.sha),
        ))
    }

    /// Disable pull request auto-merge (GraphQL; falls back to legacy DELETE).
    pub async fn disable_auto_merge(&self, pr: u64) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Pull {
            node_id: String,
        }
        let pull: Pull = match self.get_json(&format!("/pulls/{pr}")).await {
            Ok(p) => p,
            Err(e) => {
                let _ = self.delete(&format!("/pulls/{pr}/merge")).await;
                return Err(e);
            }
        };
        let query = "mutation($id: ID!) { disablePullRequestAutoMerge(input: {pullRequestId: $id}) { clientMutationId } }";
        let vars = json!({ "id": pull.node_id });
        if self.post_graphql(query, vars).await.is_ok() {
            return Ok(());
        }
        self.delete(&format!("/pulls/{pr}/merge")).await
    }

    pub async fn create_commit_status(
        &self,
        sha: &str,
        context: &str,
        description: &str,
        state: &str,
    ) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Status {}
        let _s: Status = self
            .post_json(
                &format!("/statuses/{sha}"),
                json!({
                    "state": state,
                    "context": context,
                    "description": description,
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn merge_pull(
        &self,
        pr: u64,
        expected_sha: Option<&str>,
    ) -> Result<(), EffectsError> {
        let mut body = json!({ "merge_method": "squash" });
        if let Some(sha) = expected_sha {
            body["sha"] = json!(sha);
        }
        self.put_empty(&format!("/pulls/{pr}/merge"), body).await
    }

    pub async fn delete_branch_ref(&self, ref_suffix: &str) -> Result<(), EffectsError> {
        self.delete(&format!("/git/refs/heads/{ref_suffix}")).await
    }

    pub async fn create_branch_ref(&self, ref_suffix: &str, sha: &str) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Created {}
        let body = json!({
            "ref": format!("refs/heads/{ref_suffix}"),
            "sha": sha,
        });
        for attempt in 0..2 {
            if ref_suffix.starts_with(self.config.batch_ref_prefix.as_str()) {
                let _ = self.delete_branch_ref(ref_suffix).await;
            }
            match self.post_json::<Created>("/git/refs", body.clone()).await {
                Ok(_created) => return Ok(()),
                Err(e) if attempt == 0 && e.to_string().contains("422") => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub async fn pull_files(&self, pr: u64) -> Result<Vec<PullFile>, EffectsError> {
        let mut out = Vec::new();
        for page in 1..=20 {
            let files: Vec<PullFile> = self
                .get_json(&format!("/pulls/{pr}/files?per_page=100&page={page}"))
                .await?;
            let n = files.len();
            out.extend(files);
            if n < 100 {
                break;
            }
        }
        Ok(out)
    }

    pub async fn post_issue_comment(&self, pr: u64, body: &str) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Comment {}
        let _c: Comment = self
            .post_json(&format!("/issues/{pr}/comments"), json!({ "body": body }))
            .await?;
        Ok(())
    }

    pub async fn list_open_pulls(&self) -> Result<Vec<ListedPull>, EffectsError> {
        #[derive(Deserialize)]
        struct PullRow {
            number: u64,
            draft: Option<bool>,
            mergeable_state: Option<String>,
            body: Option<String>,
            labels: Vec<Label>,
            auto_merge: Option<serde_json::Value>,
            base: BaseRef,
        }
        #[derive(Deserialize)]
        struct BaseRef {
            r#ref: String,
        }
        #[derive(Deserialize)]
        struct Label {
            name: String,
        }
        let label = self.config.armed_label.as_deref();
        let auto_merge = self.config.armed_auto_merge;
        let target = self.config.target_branch.as_str();
        let mut out = Vec::new();
        for page in 1..=10 {
            let rows: Vec<PullRow> = self
                .get_json(&format!(
                    "/pulls?state=open&per_page=100&page={page}&base={target}"
                ))
                .await?;
            let n = rows.len();
            out.extend(rows.into_iter().filter(|row| {
                if row.draft.unwrap_or(false) {
                    return false;
                }
                if row.base.r#ref != target {
                    return false;
                }
                let by_label = label.is_some_and(|want| row.labels.iter().any(|l| l.name == want));
                let by_auto = auto_merge && row.auto_merge.is_some();
                match (label, auto_merge) {
                    (None, false) => true,
                    (Some(_), false) => by_label,
                    (None, true) => by_auto,
                    (Some(_), true) => by_label || by_auto,
                }
            }));
            if n < 100 {
                break;
            }
        }
        Ok(out
            .into_iter()
            .map(|row| ListedPull {
                number: row.number,
                mergeable_state: row.mergeable_state,
                body: row.body,
            })
            .collect())
    }

    pub async fn merge_heads_into_ref(
        &self,
        ref_suffix: &str,
        head_sha: &str,
    ) -> Result<Revision, EffectsError> {
        #[derive(Deserialize)]
        struct MergeResp {
            sha: String,
        }
        let merged: MergeResp = self
            .post_json(
                "/merges",
                json!({
                    "base": ref_suffix,
                    "head": head_sha,
                    "commit_message": format!("coalesce speculative merge ({head_sha})"),
                }),
            )
            .await?;
        Ok(Revision(merged.sha))
    }

    pub async fn dispatch_actions_workflow(
        &self,
        workflow_file: &str,
        git_ref: &str,
        input: Option<(&str, &str)>,
    ) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Workflow {
            id: u64,
        }
        let wf: Workflow = self
            .get_json(&format!("/actions/workflows/{workflow_file}"))
            .await?;
        let url = self.api_url(&format!("/actions/workflows/{}/dispatches", wf.id));
        let body = input.map_or_else(
            || json!({ "ref": git_ref }),
            |(key, value)| json!({ "ref": git_ref, "inputs": { (key): value } }),
        );
        let response =
            retry::send_with_retry(|| self.authed(self.http.post(&url).json(&body)), "POST")
                .await?;
        if !response.status().is_success() {
            return Err(EffectsError::Ci(format!(
                "GitHub workflow dispatch: {}",
                response.status()
            )));
        }
        Ok(())
    }

    pub async fn dispatched_workflow_runs_at_head(
        &self,
        workflow: &str,
        branch: &str,
        revision: &Revision,
    ) -> Result<Vec<u64>, EffectsError> {
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<RunRow>,
        }
        #[derive(Deserialize)]
        struct RunRow {
            id: u64,
            head_sha: String,
        }
        let url = self.api_url(&format!("/actions/workflows/{workflow}/runs"));
        let query = [
            ("branch", branch),
            ("head_sha", revision.0.as_str()),
            ("event", "workflow_dispatch"),
            ("per_page", "10"),
        ];
        let response =
            retry::send_with_retry(|| self.authed(self.http.get(&url).query(&query)), "GET")
                .await?;
        let runs: Runs = response
            .json()
            .await
            .map_err(|err| EffectsError::Ci(err.to_string()))?;
        Ok(runs
            .workflow_runs
            .into_iter()
            .filter(|run| run.head_sha == revision.0)
            .map(|run| run.id)
            .collect())
    }

    pub async fn latest_workflow_run_id_for_branch(
        &self,
        branch: &str,
    ) -> Result<Option<u64>, EffectsError> {
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<RunRow>,
        }
        #[derive(Deserialize)]
        struct RunRow {
            id: u64,
            #[allow(dead_code)]
            status: String,
        }
        let path = format!("/actions/runs?branch={branch}&per_page=5&event=workflow_dispatch");
        let runs: Runs = self.get_json(&path).await?;
        Ok(runs.workflow_runs.first().map(|r| r.id))
    }

    pub async fn list_check_runs_for_sha(
        &self,
        sha: &str,
    ) -> Result<Vec<CheckRunRow>, EffectsError> {
        #[derive(Deserialize)]
        struct Resp {
            check_runs: Vec<Row>,
        }
        #[derive(Deserialize)]
        struct Row {
            name: String,
            status: String,
            conclusion: Option<String>,
        }
        let resp: Resp = self
            .get_json(&format!("/commits/{sha}/check-runs?per_page=100"))
            .await?;
        Ok(resp
            .check_runs
            .into_iter()
            .map(|r| CheckRunRow {
                name: r.name,
                status: r.status,
                conclusion: r.conclusion,
            })
            .collect())
    }

    pub async fn workflow_jobs(&self, run_id: u64) -> Result<Vec<WorkflowJob>, EffectsError> {
        #[derive(Deserialize)]
        struct Jobs {
            jobs: Vec<WorkflowJob>,
        }
        let jobs: Jobs = self
            .get_json(&format!("/actions/runs/{run_id}/jobs?per_page=20"))
            .await?;
        Ok(jobs.jobs)
    }

    pub async fn workflow_run_log_excerpt(&self, run_id: u64) -> Result<String, EffectsError> {
        let jobs = self.workflow_jobs(run_id).await?;
        let failed = jobs
            .iter()
            .find(|j| j.conclusion.as_deref() == Some("failure"))
            .or(jobs.first());
        let Some(job) = failed else {
            return Ok(String::new());
        };
        self.workflow_job_log_excerpt(job).await
    }

    pub async fn workflow_job_log_excerpt(
        &self,
        job: &WorkflowJob,
    ) -> Result<String, EffectsError> {
        let url = self.api_url(&format!("/actions/jobs/{}/logs", job.id));
        let res = self
            .http
            .get(&url)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, "application/vnd.github+json")
            .header(USER_AGENT, "coalesce-connectors")
            .send()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if !res.status().is_success() {
            return Ok(format!(
                "job {} ({}) failed; log unavailable",
                job.name, job.id
            ));
        }
        let text = res
            .text()
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if let (Some((prefix, _)), Some((tail, _))) = (
            text.char_indices().nth(32_000),
            text.char_indices().rev().nth(32_000),
        ) {
            if prefix < tail {
                return Ok(format!("{}\n{}", &text[..prefix], &text[tail..]));
            }
        }
        Ok(text)
    }

    /// Parse `#N` from GitHub merge/squash commit messages.
    pub fn pull_request_from_merge_message(message: &str) -> Option<u64> {
        let lower = message.to_ascii_lowercase();
        if let Some(idx) = lower.find("merge pull request #") {
            let rest = &message[idx + "merge pull request #".len()..];
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            return num.parse().ok();
        }
        if let Some(open) = message.rfind('(') {
            if let Some(close) = message[open..].find(')') {
                let inner = message[open + 1..open + close].trim();
                if let Some(stripped) = inner.strip_prefix('#') {
                    return stripped.parse().ok();
                }
            }
        }
        None
    }

    /// PR numbers merged into a batch branch (merge commits), queue order oldest-first.
    pub async fn pull_requests_on_branch_ref(
        &self,
        ref_full: &str,
    ) -> Result<Vec<u64>, EffectsError> {
        let sha = ref_full.strip_prefix("refs/heads/").unwrap_or(ref_full);
        #[derive(Deserialize)]
        struct CommitRow {
            commit: CommitMsg,
        }
        #[derive(Deserialize)]
        struct CommitMsg {
            message: String,
        }
        let path = format!("/commits?sha={sha}&per_page=50");
        let rows: Vec<CommitRow> = match self.get_json(&path).await {
            Ok(rows) => rows,
            Err(EffectsError::Vcs(msg)) if msg.contains("404") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut prs = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for row in rows.iter().rev() {
            if let Some(n) = Self::pull_request_from_merge_message(&row.commit.message) {
                if seen.insert(n) {
                    prs.push(n);
                }
            }
        }
        Ok(prs)
    }

    pub async fn combined_status_ok(&self, sha: &str) -> Result<bool, EffectsError> {
        #[derive(Deserialize)]
        struct Status {
            state: String,
        }
        let path = format!("/commits/{sha}/status");
        let s: Status = self.get_json(&path).await?;
        Ok(s.state == "success")
    }
}
