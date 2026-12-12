use crate::github::config::GitHubConfig;
use coalesce_effects::EffectsError;
use coalesce_engine::Revision;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;

const API_VERSION: &str = "application/vnd.github+json";

#[derive(Clone, Debug)]
pub struct ListedPull {
    pub number: u64,
    pub mergeable_state: Option<String>,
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

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
    ) -> Result<T, EffectsError> {
        let url = self.api_url(path);
        let res = self
            .http
            .get(&url)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-connectors")
            .send()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))?;
        if res.status() == StatusCode::NOT_FOUND {
            return Err(EffectsError::Vcs(format!("GitHub GET 404: {path}")));
        }
        if !res.status().is_success() {
            return Err(EffectsError::Vcs(format!(
                "GitHub GET {}: {}",
                path,
                res.status()
            )));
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
        let res = self
            .http
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-connectors")
            .json(&body)
            .send()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))?;
        if !res.status().is_success() {
            return Err(EffectsError::Vcs(format!(
                "GitHub POST {}: {}",
                path,
                res.status()
            )));
        }
        res.json()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))
    }

    async fn put_empty(&self, path: &str, body: serde_json::Value) -> Result<(), EffectsError> {
        let url = self.api_url(path);
        let res = self
            .http
            .put(&url)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ACCEPT, API_VERSION)
            .header(USER_AGENT, "coalesce-connectors")
            .json(&body)
            .send()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()))?;
        if !res.status().is_success() {
            return Err(EffectsError::Vcs(format!(
                "GitHub PUT {}: {}",
                path,
                res.status()
            )));
        }
        Ok(())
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

    pub async fn merge_pull(&self, pr: u64, expected_sha: Option<&str>) -> Result<(), EffectsError> {
        let mut body = json!({ "merge_method": "squash" });
        if let Some(sha) = expected_sha {
            body["sha"] = json!(sha);
        }
        self.put_empty(&format!("/pulls/{pr}/merge"), body).await
    }

    pub async fn create_branch_ref(&self, ref_suffix: &str, sha: &str) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Created {}
        let _created: Created = self
            .post_json(
                "/git/refs",
                json!({
                    "ref": format!("refs/heads/{ref_suffix}"),
                    "sha": sha,
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn pull_changed_paths(&self, pr: u64) -> Result<Vec<String>, EffectsError> {
        #[derive(Deserialize)]
        struct FileEntry {
            filename: String,
        }
        let files: Vec<FileEntry> = self.get_json(&format!("/pulls/{pr}/files")).await?;
        Ok(files.into_iter().map(|f| f.filename).collect())
    }

    pub async fn post_issue_comment(&self, pr: u64, body: &str) -> Result<(), EffectsError> {
        #[derive(Deserialize)]
        struct Comment {}
        let _c: Comment = self
            .post_json(
                &format!("/issues/{pr}/comments"),
                json!({ "body": body }),
            )
            .await?;
        Ok(())
    }

    pub async fn list_open_pulls(&self) -> Result<Vec<ListedPull>, EffectsError> {
        #[derive(Deserialize)]
        struct PullRow {
            number: u64,
            mergeable_state: Option<String>,
            labels: Vec<Label>,
            auto_merge: Option<serde_json::Value>,
        }
        #[derive(Deserialize)]
        struct Label {
            name: String,
        }
        let rows: Vec<PullRow> = self
            .get_json("/pulls?state=open&per_page=100")
            .await?;
        let label = self.config.armed_label.as_deref();
        let auto_merge = self.config.armed_auto_merge;
        Ok(rows
            .into_iter()
            .filter(|row| {
                let by_label =
                    label.is_some_and(|want| row.labels.iter().any(|l| l.name == want));
                let by_auto = auto_merge && row.auto_merge.is_some();
                match (label, auto_merge) {
                    (None, false) => true,
                    (Some(_), false) => by_label,
                    (None, true) => by_auto,
                    (Some(_), true) => by_label || by_auto,
                }
            })
            .map(|row| ListedPull {
                number: row.number,
                mergeable_state: row.mergeable_state,
            })
            .collect())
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