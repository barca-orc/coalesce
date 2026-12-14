use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepotConfig {
    /// Passed to workflow `workflow_dispatch` inputs (runner routing).
    pub project_id: String,
    pub owner: String,
    pub repo: String,
    /// Workflow path relative to repo root (Depot CI `DispatchWorkflow`), e.g. `.depot/workflows/pr-checks.yml`.
    #[serde(default = "default_workflow_path")]
    pub workflow_path: String,
    /// Optional target workflow that accepts a JSON `coalesce_test_order` input.
    #[serde(default)]
    pub ordered_ci_workflow: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    /// Depot Connect API base (`https://api.depot.dev`), not GitHub.
    #[serde(default = "default_api_base")]
    pub api_base: String,
}

fn default_workflow_path() -> String {
    ".depot/workflows/pr-checks.yml".into()
}

fn default_api_base() -> String {
    "https://api.depot.dev".into()
}

impl DepotConfig {
    pub fn new(
        project_id: impl Into<String>,
        owner: impl Into<String>,
        repo: impl Into<String>,
    ) -> Self {
        Self {
            project_id: project_id.into(),
            owner: owner.into(),
            repo: repo.into(),
            workflow_path: default_workflow_path(),
            ordered_ci_workflow: None,
            token: None,
            api_base: default_api_base(),
        }
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    pub fn repo_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}
