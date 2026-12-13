//! Historical failure replay (checklist C13): fixture trees → decision vs answer key.

use crate::failure_pipeline::{
    run_failure_pipeline_on_case, FailurePipelineError, FailurePipelineResult,
};
use coalesce_blame::{
    materialize_batch_tree, merge_job_observations, merge_solo_from_job_records,
    normalize_failure_ids, BatchBlameAnswer, BatchBlameCase, JobObservationFile,
};
use coalesce_connectors::{depot::JobStatus, observed_from_depot_jobs};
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
pub fn outcome_kind_from_decision(
    decision: &coalesce_blame::BatchOutcomeDecision,
) -> FailureOutcomeKind {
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
    pub expected_outcome: FailureOutcomeKind,
    pub no_fix: bool,
    /// `no_fix` set but we would reject someone.
    pub no_fix_violation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FailureReplayReport {
    pub corpus: String,
    pub cases_run: usize,
    pub passed: usize,
    pub failed: usize,
    pub deferred_cases: usize,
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

fn expected_outcome_from_answer(answer: &BatchBlameAnswer) -> FailureOutcomeKind {
    if answer.retry && answer.reject.is_empty() {
        FailureOutcomeKind::Retry
    } else if !answer.reject.is_empty() {
        FailureOutcomeKind::Reject
    } else if !answer.land.is_empty() {
        FailureOutcomeKind::Land
    } else {
        FailureOutcomeKind::Defer
    }
}

fn row_from_pipeline(
    pipeline: &FailurePipelineResult,
    answer: &BatchBlameAnswer,
    meta: &FailureReplayMeta,
) -> FailureReplayCaseRow {
    let expected_outcome = expected_outcome_from_answer(answer);
    let mut expected_reject = answer.reject.clone();
    let mut expected_land = answer.land.clone();
    expected_reject.sort();
    expected_land.sort();
    let mut reject = pipeline.decision.reject.clone();
    let mut land = pipeline.decision.land.clone();
    reject.sort();
    land.sort();
    let outcome = outcome_kind_from_decision(&pipeline.decision);
    let matches_answer = if meta.no_fix {
        reject == expected_reject && reject.is_empty() && pipeline.decision.retry == answer.retry
    } else if expected_outcome == FailureOutcomeKind::Defer {
        outcome == FailureOutcomeKind::Defer
    } else {
        reject == expected_reject
            && land == expected_land
            && pipeline.decision.retry == answer.retry
            && outcome == expected_outcome
    };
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
        expected_outcome,
        no_fix: meta.no_fix,
        no_fix_violation,
        error: None,
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ProductionObservationOverlay {
    #[serde(default)]
    jobs: Vec<JobStatus>,
    #[serde(default)]
    tip_failed_tests: Vec<String>,
    #[serde(default)]
    retry_passed: bool,
}

/// Merge optional `log.txt` + `observed_depot.json` over `case.json` (production import).
fn overlay_production_observation(
    case_dir: &Path,
    case: &mut BatchBlameCase,
) -> Result<(), FailureReplayError> {
    let overlay_path = case_dir.join("observed_depot.json");
    let overlay: ProductionObservationOverlay = if overlay_path.is_file() {
        let text = fs::read_to_string(&overlay_path)?;
        serde_json::from_str(&text)?
    } else {
        ProductionObservationOverlay::default()
    };
    let log_path = case_dir.join("log.txt");
    if log_path.is_file() || !overlay.jobs.is_empty() {
        let log_text = fs::read_to_string(&log_path).unwrap_or_default();
        if !log_text.is_empty() {
            case.observed.log_excerpt = log_text.clone();
        }
        let observed = observed_from_depot_jobs(&overlay.jobs, &log_text);
        if !observed.batch_failed.is_empty() {
            case.observed.batch_failed = observed.batch_failed;
        }
        if log_suggests_infrastructure_flake(&log_text) {
            case.observed.deterministic = Some(false);
        } else if let Some(d) = observed.deterministic {
            case.observed.deterministic = Some(d);
        }
    }
    if overlay.retry_passed {
        case.observed.deterministic = Some(false);
    }
    if !overlay.tip_failed_tests.is_empty() {
        case.observed.develop_failed = overlay.tip_failed_tests;
    }
    overlay_job_file(case_dir, "observed_jobs.json", case)?;
    overlay_job_file(case_dir, "tip_jobs.json", case)?;
    Ok(())
}

fn log_suggests_infrastructure_flake(log: &str) -> bool {
    log.contains("ConnectionRefusedError")
        || log.contains("Connection refused")
        || log.contains("ECONNREFUSED")
        || log.contains("Temporary failure in name resolution")
}

fn overlay_job_file(
    case_dir: &Path,
    name: &str,
    case: &mut BatchBlameCase,
) -> Result<(), FailureReplayError> {
    let path = case_dir.join(name);
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&path)?;
    let file: JobObservationFile = serde_json::from_str(&text).map_err(|e| {
        FailureReplayError::Corpus(format!("{}: invalid JSON overlay: {e}", path.display()))
    })?;
    merge_job_observations(&mut case.observed, &file);
    merge_solo_from_job_records(&mut case.observed, &file, &case.arming_order);
    Ok(())
}

pub fn replay_failure_case(case_dir: &Path) -> Result<FailureReplayCaseRow, FailureReplayError> {
    let case_json = fs::read_to_string(case_dir.join("case.json"))?;
    let mut case: BatchBlameCase = serde_json::from_str(&case_json)?;
    overlay_production_observation(case_dir, &mut case)?;
    let use_overlay = case_dir.join("observed_depot.json").is_file()
        || case_dir.join("log.txt").is_file()
        || case_dir.join("observed_jobs.json").is_file()
        || case_dir.join("tip_jobs.json").is_file()
        || case.materialize.git_repo.is_some();
    let pipeline = if use_overlay {
        let tmp = tempfile::tempdir().map_err(FailureReplayError::Io)?;
        materialize_batch_tree(case_dir, &case, tmp.path())
            .map_err(|e| FailureReplayError::Corpus(e.to_string()))?;
        normalize_failure_ids(tmp.path(), &case.language, &mut case.observed.batch_failed);
        run_failure_pipeline_on_case(tmp.path(), case)?
    } else {
        let tmp = tempfile::tempdir().map_err(FailureReplayError::Io)?;
        materialize_batch_tree(case_dir, &case, tmp.path())
            .map_err(|e| FailureReplayError::Corpus(e.to_string()))?;
        normalize_failure_ids(tmp.path(), &case.language, &mut case.observed.batch_failed);
        run_failure_pipeline_on_case(tmp.path(), case)?
    };
    let answer_json = fs::read_to_string(case_dir.join("answer.json"))?;
    let answer: BatchBlameAnswer = serde_json::from_str(&answer_json)?;
    let meta = load_replay_meta(case_dir);
    Ok(row_from_pipeline(&pipeline, &answer, &meta))
}

pub fn replay_failure_corpus(corpus: &Path) -> Result<FailureReplayReport, FailureReplayError> {
    let case_dirs = discover_corpus_cases(corpus)?;
    let mut results = Vec::with_capacity(case_dirs.len());
    for case_dir in &case_dirs {
        match replay_failure_case(case_dir) {
            Ok(row) => results.push(row),
            Err(e) => {
                let id = case_dir
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| case_dir.display().to_string());
                results.push(FailureReplayCaseRow {
                    id,
                    outcome: FailureOutcomeKind::Defer,
                    reject: vec![],
                    land: vec![],
                    retry: false,
                    expected_reject: vec![],
                    expected_land: vec![],
                    expected_retry: false,
                    matches_answer: false,
                    expected_outcome: FailureOutcomeKind::Defer,
                    no_fix: false,
                    no_fix_violation: false,
                    error: Some(e.to_string()),
                });
            }
        }
    }
    let passed = results.iter().filter(|r| r.matches_answer).count();
    let deferred_cases = results
        .iter()
        .filter(|r| r.expected_outcome == FailureOutcomeKind::Defer)
        .count();
    let no_fix_violations = results.iter().filter(|r| r.no_fix_violation).count();
    let failed = results.len() - passed;
    Ok(FailureReplayReport {
        corpus: corpus.display().to_string(),
        cases_run: results.len(),
        passed,
        failed,
        deferred_cases,
        no_fix_violations,
        results,
    })
}
