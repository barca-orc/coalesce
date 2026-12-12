use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepotConfig {
    /// Depot project id (passed as workflow input for runner routing).
    pub project_id: String,
    pub owner: String,
    pub repo: String,
    /// Repository workflow file to dispatch (default `pr-checks.yml`).
    #[serde(default = "default_workflow")]
    pub workflow_file: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default = "default_api_base")]
    pub api_base: String,
}

fn default_workflow() -> String {
    "pr-checks.yml".into()
}

fn default_api_base() -> String {
    "https://api.github.com".into()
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
            workflow_file: default_workflow(),
            token: None,
            api_base: default_api_base(),
        }
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }
}