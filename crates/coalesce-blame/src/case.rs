use crate::failure_classifier::{CiJobObservation, ClassifyFailureInput, FailureClass};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MaterializeSpec {
    pub git_repo: Option<PathBuf>,
    pub base_sha: Option<String>,
    /// PR number (string) → commit SHA applied on top of base in arming order.
    #[serde(default)]
    pub pr_commits: HashMap<String, String>,
    /// PR number → ordered commits applied in sequence (multi-commit PRs).
    #[serde(default)]
    pub pr_commit_sequences: HashMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BatchBlameCase {
    pub id: String,
    pub language: String,
    #[serde(default)]
    pub summary: String,
    pub arming_order: Vec<u64>,
    pub prs: Vec<PullRequestMeta>,
    pub observed: ObservedFailures,
    #[serde(default)]
    pub materialize: MaterializeSpec,
    /// Paths under fixture `base/` (replay only); used for graph elimination.
    #[serde(skip, default)]
    pub base_fixture_files: BTreeSet<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PullRequestMeta {
    pub number: u64,
    #[serde(default)]
    pub title: String,
    pub changed_files: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ObservedFailures {
    #[serde(default)]
    pub develop_failed: Vec<String>,
    #[serde(default)]
    pub batch_failed: Vec<String>,
    #[serde(default)]
    pub deterministic: Option<bool>,
    #[serde(default)]
    pub solo_on_tip_failed: HashMap<u64, Vec<String>>,
    #[serde(default)]
    pub legs: HashMap<String, String>,
    #[serde(default)]
    pub legs_run_on_pr: HashMap<u64, Vec<String>>,
    #[serde(default)]
    pub batch_env: HashMap<String, String>,
    #[serde(default)]
    pub run: Vec<String>,
    /// CI log excerpt (replay / production overlay).
    #[serde(default)]
    pub log_excerpt: String,
}

impl ObservedFailures {
    pub fn classify_signal(
        &self,
        failed: &str,
        retry_passed: Option<bool>,
    ) -> ClassifyFailureInput {
        ClassifyFailureInput {
            batch_failed: true,
            tip_failed: self.develop_failed.iter().any(|f| f == failed),
            retry: retry_passed.map(|ok| CiJobObservation { failed: !ok }),
            deterministic: self.deterministic.unwrap_or(true),
        }
    }

    pub fn failure_class_for(&self, failed: &str, retry_passed: Option<bool>) -> FailureClass {
        crate::failure_classifier::classify_failure(&self.classify_signal(failed, retry_passed))
    }
}

#[derive(Debug, Deserialize)]
pub struct BatchBlameAnswer {
    #[serde(default)]
    pub failures: Vec<AnswerFailure>,
    #[serde(default)]
    pub reject: Vec<u64>,
    #[serde(default)]
    pub land: Vec<u64>,
    #[serde(default)]
    pub retry: bool,
}

#[derive(Debug, Deserialize)]
pub struct InvisibleImport {
    pub pr: u64,
    #[serde(default)]
    pub file: PathBuf,
    #[serde(default)]
    pub why: String,
    /// When false, import blame must not count this PR as an extra suspect (see fixture `answer.json`).
    #[serde(default = "default_true")]
    pub expect_suspect: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct AnswerFailure {
    pub failed: String,
    #[serde(default)]
    pub cause: String,
    #[serde(default)]
    pub implicated_by_imports: Vec<u64>,
    #[serde(default)]
    pub invisible_to_imports: Vec<InvisibleImport>,
    #[serde(default)]
    pub culprit_sets: Vec<Vec<u64>>,
}
