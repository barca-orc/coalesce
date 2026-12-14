use serde::{Deserialize, Serialize};

/// How shadow observe matches legacy queue batch refs on Depot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObserveBatchRefMode {
    /// `refs/heads/{prefix}{batch_id}` (coalesce-native).
    #[default]
    ExactBatchId,
    /// `{prefix}*` with exact revision SHA (other queues with different id in ref).
    PrefixAndSha,
    /// `{prefix}{pr}-{pr}-…` suffix lists PR numbers (batch-queue style).
    PrSuffix,
    /// `{prefix}*` + SHA; PR list from merge commits on the batch branch (run-id refs).
    MergeCommitPrs,
}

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
    /// Override engine `max_batch_size` when set (sync-host persists into snapshot).
    #[serde(default)]
    pub max_batch_size: Option<usize>,
    /// When shadow-observing the legacy queue, match Depot runs on this ref prefix instead.
    #[serde(default)]
    pub observe_batch_ref_prefix: Option<String>,
    #[serde(default)]
    pub observe_batch_ref_mode: ObserveBatchRefMode,
    /// Commit status context after land (Sciemo: `batch-queue / tested`).
    #[serde(default = "default_tested_status_context")]
    pub tested_status_context: String,
    /// Best-effort `DELETE /pulls/{id}/merge` (disable auto-merge) before rejection comment.
    #[serde(default = "default_true")]
    pub disarm_auto_merge_on_evict: bool,
    /// Optional workflow file name for dispatch (repository-relative).
    pub ci_workflow: Option<String>,
    /// Optional target workflow that accepts a JSON `coalesce_test_order` input.
    #[serde(default)]
    pub ordered_ci_workflow: Option<String>,
    /// Opt-in diagnostic workflow and provider check keys it can run independently.
    #[serde(default)]
    pub scoped_ci: Option<ScopedCiConfig>,
    /// PAT or app installation token; falls back to `GITHUB_TOKEN` env.
    #[serde(default)]
    pub token: Option<String>,
    /// REST base (`https://api.github.com` or wiremock in tests).
    #[serde(default = "default_api_base")]
    pub api_base: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScopedCiConfig {
    pub workflow: String,
    pub independent_checks: Vec<String>,
    /// Stable job key that attests to completion of the entire requested selection.
    pub receipt_job: Option<String>,
    /// Additional repository paths that control CI behavior.
    #[serde(default)]
    pub ci_paths: Vec<std::path::PathBuf>,
}

fn default_target_branch() -> String {
    "main".into()
}

fn default_batch_prefix() -> String {
    "coalesce/batch-".into()
}

fn default_tested_status_context() -> String {
    "batch-queue / tested".into()
}

fn default_true() -> bool {
    true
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
            max_batch_size: None,
            observe_batch_ref_prefix: None,
            observe_batch_ref_mode: ObserveBatchRefMode::default(),
            tested_status_context: default_tested_status_context(),
            disarm_auto_merge_on_evict: true,
            ci_workflow: None,
            ordered_ci_workflow: None,
            scoped_ci: None,
            token: None,
            api_base: default_api_base(),
        }
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }
}
