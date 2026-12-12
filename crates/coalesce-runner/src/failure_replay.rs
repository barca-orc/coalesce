//! Historical failure replay (checklist C13): fixture trees → decision vs answer key.

use crate::failure_pipeline::{run_failure_pipeline, FailurePipelineError, FailurePipelineResult};
use coalesce_blame::BatchBlameAnswer;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureOutcomeKind {
    Reject,
    Retry,
    Defer,
    Land,
}

/// High-level operator outcome derived from [`coalesce_blame::BatchOutcomeDecision`].
pub fn outcome_kind_from_decision(decision: &coalesce_blame::BatchOutcomeDecision) -> FailureOutcomeKind {
    if decision.retry && decision.reject.is_empty() {
        return FailureOutcomeKind::Retry;
    }
    if decision.reject.is_empty() && decision.land.is_empty() {
        return FailureOutcomeKind::Defer;
    }
    if decision.reject.is_empty() && !decision.land.is_empty() {
        return FailureOutcomeKind::Land;
    }
    FailureOutcomeKind::Reject
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FailureReplayMeta {
    /// Production “needed no fix” — replay must not reject anyone.
    #[serde(default)]
    pub no_fix: bool,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FailureReplayCaseRow {
    pub id: String,
    pub outcome: FailureOutcomeKind,
    pub reject: Vec<u64>,
    pub land: Vec<u64>,
    pub retry: bool,
    pub expected_reject: Vec<u64>,
    pub expected_land: Vec<u64>,
    pub expected_retry: bool,
    pub matches_answer: bool,
    pub no_fix: bool,
    /// `no_fix` set but we would reject someone.
    pub no_fix_violation: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FailureReplayReport {
    pub corpus: String,
    pub cases_run: usize,
    pub passed: usize,
    pub failed: usize,
    pub no_fix_violations: usize,
    pub results: Vec<FailureReplayCaseRow>,
}

#[derive(Debug, thiserror::Error)]
pub enum FailureReplayError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("pipeline: {0}")]
    Pipeline(#[from] FailurePipelineError),
    #[error("corpus: {0}")]
    Corpus(String),
}

pub fn discover_corpus_cases(corpus: &Path) -> Result<Vec<PathBuf>, FailureReplayError> {
    if corpus.join("case.json").is_file() {
        return Ok(vec![corpus.to_path_buf()]);
    }
    let cases_dir = if corpus.join("cases").is_dir() {
        corpus.join("cases")
    } else {
        corpus.to_path_buf()
    };
    if !cases_dir.is_dir() {
        return Err(FailureReplayError::Corpus(format!(
            "not a case dir or cases/: {}",
            corpus.display()
        )));
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&cases_dir)? {
        let entry = entry?;
        if entry.path().join("case.json").is_file() {
            out.push(entry.path());
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(FailureReplayError::Corpus(format!(
            "no case.json under {}",
            cases_dir.display()
        )));
    }
    Ok(out)
}

fn load_replay_meta(case_dir: &Path) -> FailureReplayMeta {
    let path = case_dir.join("replay.json");
    if !path.is_file() {
        return FailureReplayMeta::default();
    }
    let text = fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn row_from_pipeline(
    pipeline: &FailurePipelineResult,
    answer: &BatchBlameAnswer,
    meta: &FailureReplayMeta,
) -> FailureReplayCaseRow {
    let mut expected_reject = answer.reject.clone();
    let mut expected_land = answer.land.clone();
    expected_reject.sort();
    expected_land.sort();
    let mut reject = pipeline.decision.reject.clone();
    let mut land = pipeline.decision.land.clone();
    reject.sort();
    land.sort();
    let matches_answer = reject == expected_reject
        && land == expected_land
        && pipeline.decision.retry == answer.retry;
    let outcome = outcome_kind_from_decision(&pipeline.decision);
    let no_fix_violation = meta.no_fix && !reject.is_empty();
    FailureReplayCaseRow {
        id: pipeline.case.id.clone(),
        outcome,
        reject,
        land,
        retry: pipeline.decision.retry,
        expected_reject,
        expected_land,
        expected_retry: answer.retry,
        matches_answer: matches_answer && !no_fix_violation,
        no_fix: meta.no_fix,
        no_fix_violation,
    }
}

pub fn replay_failure_case(case_dir: &Path) -> Result<FailureReplayCaseRow, FailureReplayError> {
    let pipeline = run_failure_pipeline(case_dir)?;
    let answer_json = fs::read_to_string(case_dir.join("answer.json"))?;
    let answer: BatchBlameAnswer = serde_json::from_str(&answer_json)?;
    let meta = load_replay_meta(case_dir);
    Ok(row_from_pipeline(&pipeline, &answer, &meta))
}

pub fn replay_failure_corpus(corpus: &Path) -> Result<FailureReplayReport, FailureReplayError> {
    let case_dirs = discover_corpus_cases(corpus)?;
    let mut results = Vec::with_capacity(case_dirs.len());
    for case_dir in &case_dirs {
        results.push(replay_failure_case(case_dir)?);
    }
    let passed = results.iter().filter(|r| r.matches_answer).count();
    let no_fix_violations = results.iter().filter(|r| r.no_fix_violation).count();
    let failed = results.len() - passed;
    Ok(FailureReplayReport {
        corpus: corpus.display().to_string(),
        cases_run: results.len(),
        passed,
        failed,
        no_fix_violations,
        results,
    })
}