use crate::failure_classifier::{CiJobObservation, ClassifyFailureInput, FailureClass};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    /// PR → file → what the change did to its code. Missing: unknown.
    #[serde(skip, default)]
    pub file_changes: BTreeMap<u64, BTreeMap<PathBuf, FileChange>>,
}

/// One PR's change to one file, ignoring comments and blank lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileChange {
    pub code_lines: usize,
    /// Names defined on changed lines (`TAX = ...`, `def cost`, `export const X`).
    pub names: BTreeSet<String>,
    /// Some changed line defines no name (a body edit): it may affect anything in the file.
    pub body_edit: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PullRequestMeta {
    pub number: u64,
    #[serde(default)]
    pub title: String,
    pub changed_files: Vec<PathBuf>,
}

/// What the target branch's own CI run showed for the failing tests.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetResult {
    /// No target run recorded, or its jobs were skipped.
    #[default]
    Unknown,
    Passed,
    Failed,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ObservedFailures {
    /// Explicit target result. An empty `develop_failed` alone does not mean the target passed.
    #[serde(default)]
    pub target: TargetResult,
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
    /// The target has a recorded result: explicit, or failing tests listed in `develop_failed`.
    pub fn target_known(&self) -> bool {
        self.target != TargetResult::Unknown || !self.develop_failed.is_empty()
    }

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
    /// PRs truly at fault, kept even when the right decision now is to defer.
    #[serde(default)]
    pub at_fault: Vec<u64>,
}

impl BatchBlameAnswer {
    /// The PR at fault for rank and elimination scoring: `at_fault`, else the first reject.
    pub fn pr_at_fault(&self) -> Option<u64> {
        self.at_fault.first().or(self.reject.first()).copied()
    }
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
