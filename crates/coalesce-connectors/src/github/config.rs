use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitHubConfig {
    pub owner: String,
    pub repo: String,
    /// Target branch tip (default `main`).
    #[serde(default = "default_target_branch")]
    pub target_branch: String,
    /// Only list open PRs with this label as armed queue candidates.
    pub armed_label: Option<String>,
    /// Include open PRs with GitHub auto-merge enabled (typical merge-queue arm).
    #[serde(default)]
    pub armed_auto_merge: bool,
    /// Prefix for speculative batch refs (e.g. `coalesce/batch-3`).
    #[serde(default = "default_batch_prefix")]
    pub batch_ref_prefix: String,
    /// Optional workflow file name for dispatch (repository-relative).
    pub ci_workflow: Option<String>,
    /// PAT or app installation token; falls back to `GITHUB_TOKEN` env.
    #[serde(default)]
    pub token: Option<String>,
    /// REST base (`https://api.github.com` or wiremock in tests).
    #[serde(default = "default_api_base")]
    pub api_base: String,
}

fn default_target_branch() -> String {
    "main".into()
}

fn default_batch_prefix() -> String {
    "coalesce/batch-".into()
}

fn default_api_base() -> String {
    "https://api.github.com".into()
}

impl GitHubConfig {
    pub fn new(owner: impl Into<String>, repo: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            repo: repo.into(),
            target_branch: default_target_branch(),
            armed_label: None,
            armed_auto_merge: false,
            batch_ref_prefix: default_batch_prefix(),
            ci_workflow: None,
            token: None,
            api_base: default_api_base(),
        }
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }
}