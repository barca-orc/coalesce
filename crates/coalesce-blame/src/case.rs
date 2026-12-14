use crate::failure_classifier::{CiJobObservation, ClassifyFailureInput, FailureClass};
use coalesce_parser::pytest_node_ids_match;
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
    /// Explicit target result. An empty `develop_failed` alone does not mean the target passed;
    /// `failed` with no tests listed says nothing about any one test.
    #[serde(default)]
    pub target: TargetResult,
    /// Failing batch tests that passed on the target.
    #[serde(default)]
    pub target_passed: Vec<String>,
    /// Tests that passed on the target when run in the failing PR suite’s order.
    #[serde(default)]
    pub target_passed_in_pr_order: Vec<String>,
    /// Tests that failed on the target when run in the failing PR suite’s order.
    #[serde(default)]
    pub target_failed_in_pr_order: Vec<String>,
    /// Failing batch tests that do not exist on the target (the batch adds them).
    #[serde(default)]
    pub target_absent: Vec<String>,
    #[serde(default)]
    pub develop_failed: Vec<String>,
    #[serde(default)]
    pub batch_failed: Vec<String>,
    #[serde(default)]
    pub deterministic: Option<bool>,
    /// The failure was seen again on a second run (a failed retry, or two failed attempts).
    #[serde(default)]
    pub repeat_failed: bool,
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
    /// The target's result for this one test is recorded: it failed there, passed there, does
    /// not exist there, or the whole target run passed.
    pub fn target_known_for(&self, failed: &str) -> bool {
        let listed = |tests: &[String]| tests.iter().any(|t| pytest_node_ids_match(t, failed));
        self.target == TargetResult::Passed
            || listed(&self.develop_failed)
            || listed(&self.target_passed)
            || listed(&self.target_absent)
            || self.target_passed_in_pr_order_for(failed)
    }

    pub(crate) fn target_passed_in_pr_order_for(&self, failed: &str) -> bool {
        let matches = |tests: &[String]| tests.iter().any(|t| pytest_node_ids_match(t, failed));
        matches(&self.target_passed_in_pr_order) && !matches(&self.target_failed_in_pr_order)
    }

    /// Every failing batch test has a recorded target result.
    pub fn target_known(&self) -> bool {
        !self.batch_failed.is_empty() && self.batch_failed.iter().all(|f| self.target_known_for(f))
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

#[cfg(test)]
mod target_tests {
    use super::*;

    fn observed(target: TargetResult, develop_failed: &[&str]) -> ObservedFailures {
        ObservedFailures {
            target,
            batch_failed: vec!["tests/a.py::t".into()],
            develop_failed: develop_failed.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn an_unrelated_red_test_on_the_target_says_nothing_about_this_one() {
        assert!(!observed(TargetResult::Unknown, &["tests/b.py::other"]).target_known());
    }

    #[test]
    fn a_failed_target_with_no_test_list_is_unknown() {
        assert!(!observed(TargetResult::Failed, &[]).target_known());
    }

    #[test]
    fn a_pass_failure_or_absence_of_this_test_is_known() {
        assert!(observed(TargetResult::Passed, &[]).target_known());
        assert!(observed(TargetResult::Unknown, &["tests/a.py::t"]).target_known());
        let mut absent = observed(TargetResult::Unknown, &[]);
        absent.target_absent = vec!["tests/a.py::t".into()];
        assert!(absent.target_known());
        let mut passed = observed(TargetResult::Failed, &["tests/b.py::other"]);
        passed.target_passed = vec!["tests/a.py::t".into()];
        assert!(passed.target_known());
    }
}
