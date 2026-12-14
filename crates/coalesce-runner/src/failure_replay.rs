//! Historical failure replay (checklist C13): fixture trees → decision vs answer key.

use crate::failure_pipeline::{
    run_failure_pipeline_on_case, FailurePipelineError, FailurePipelineResult,
};
use crate::run_accounting::{account_runs, RecordedRuns, RunAccounting, RunAccountingInput};
use coalesce_blame::{
    expected_halving_runs, expected_isolation_runs, file_index_for_case, materialize_batch_tree,
    merge_job_observations, merge_solo_from_job_records, normalize_failure_id,
    prepare_fixture_case, BatchBlameAnswer, BatchBlameCase, JobObservationFile, TargetResult,
};
use coalesce_connectors::{depot::JobStatus, observed_from_depot_jobs};
use coalesce_parser::has_test_source_extension;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

#[derive(Clone, Debug, Default)]
pub struct FailureReplayConfig {
    /// Optional directory of case folders (same names as corpus) with replacement `answer.json` files.
    pub answer_key_root: Option<PathBuf>,
    /// CI minutes per run when a case's `replay.json` gives none.
    pub minutes_per_run: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FailureReplayMeta {
    /// Production “needed no fix” — replay must not reject anyone.
    #[serde(default)]
    pub no_fix: bool,
    #[serde(default)]
    pub notes: String,
    /// Audit label only (e.g. proven / inferred); does not change scoring.
    #[serde(default)]
    pub confidence: Option<String>,
    /// Either PR in each inner vec is an acceptable `reject` for two-PR interactions.
    #[serde(default)]
    pub accept_either_reject: Vec<Vec<u64>>,
    /// Wall-clock CI minutes for one run of this repository's suite.
    #[serde(default)]
    pub ci_minutes_per_run: Option<f64>,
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
    pub breaker_prs: Vec<u64>,
    pub multi_pr: bool,
    pub matches_answer: bool,
    pub expected_outcome: FailureOutcomeKind,
    pub no_fix: bool,
    /// `no_fix` set but we would reject someone.
    pub no_fix_violation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 1-based rank of the PR at fault (`at_fault`, else `reject[0]`) in graph suspect order (first failure), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breaker_rank: Option<usize>,
    /// True if the PR at fault was graph-eliminated on every failure.
    #[serde(default)]
    pub eliminated_true_breaker: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_isolation_runs: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_halving_runs: Option<f64>,
    /// CI runs (and minutes, when known) this decision costs.
    #[serde(default)]
    pub runs: RunAccounting,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BreakerIdentification {
    pub real_breakers: usize,
    pub real_breakers_named: usize,
    pub wrong_prs_named: usize,
    pub breakers_landed: usize,
    pub cases_with_breaker_named: usize,
    /// CI runs accounted for through the decision, including projections where needed.
    pub mean_accounted_runs_to_name: Option<f64>,
}

fn breaker_identification<'a>(
    rows: impl Iterator<Item = &'a FailureReplayCaseRow>,
) -> BreakerIdentification {
    let mut result = BreakerIdentification::default();
    let mut runs = 0u64;
    for row in rows.filter(|row| row.error.is_none()) {
        result.real_breakers += row.breaker_prs.len();
        let named = row
            .reject
            .iter()
            .filter(|pr| row.breaker_prs.contains(pr))
            .count();
        result.real_breakers_named += named;
        result.wrong_prs_named += row.reject.len() - named;
        result.breakers_landed += row
            .land
            .iter()
            .filter(|pr| row.breaker_prs.contains(pr))
            .count();
        if named > 0 {
            result.cases_with_breaker_named += 1;
            runs += u64::from(row.runs.total_runs);
        }
    }
    if result.cases_with_breaker_named > 0 {
        result.mean_accounted_runs_to_name =
            Some(runs as f64 / result.cases_with_breaker_named as f64);
    }
    result
}

#[derive(Clone, Debug, Serialize)]
pub struct FailureReplayReport {
    pub identification: BreakerIdentification,
    pub multi_pr_identification: BreakerIdentification,
    pub corpus: String,
    pub cases_run: usize,
    pub passed: usize,
    pub failed: usize,
    pub deferred_cases: usize,
    pub no_fix_violations: usize,
    pub rank_scored_cases: usize,
    pub rank_top1: usize,
    pub rank_top3: usize,
    pub rank_mean: Option<f64>,
    pub eliminated_true_breaker_cases: usize,
    /// CI runs summed over cases that replayed without error.
    pub total_runs: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_runs_per_decision: Option<f64>,
    /// Minutes summed over cases with a known run time.
    pub total_minutes: f64,
    /// Cases whose run time is unknown (excluded from `total_minutes`).
    pub cases_without_minutes: usize,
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

fn answer_json_path(case_dir: &Path, config: &FailureReplayConfig) -> PathBuf {
    if let Some(root) = &config.answer_key_root {
        let id = case_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let override_path = root.join(&id).join("answer.json");
        if override_path.is_file() {
            return override_path;
        }
    }
    case_dir.join("answer.json")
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

fn graph_rank_metrics(
    pipeline: &FailurePipelineResult,
    answer: &BatchBlameAnswer,
) -> (Option<usize>, bool, Option<f64>, Option<f64>) {
    let Some(breaker) = answer.pr_at_fault() else {
        return (None, false, None, None);
    };
    let row = pipeline.blamed.first();
    let Some(row) = row else {
        return (None, false, None, None);
    };
    let eliminated = !pipeline
        .blamed
        .iter()
        .any(|b| b.implicated_prs.contains(&breaker));
    let rank = row
        .implicated_prs
        .iter()
        .position(|p| *p == breaker)
        .map(|i| i + 1);
    let n = row.implicated_prs.len();
    let isolation = if n > 1 {
        Some(expected_isolation_runs(n))
    } else {
        Some(0.0)
    };
    let halving = if n > 1 {
        Some(expected_halving_runs(n))
    } else {
        Some(0.0)
    };
    (rank, eliminated, isolation, halving)
}

fn runs_for_decision(
    pipeline: &FailurePipelineResult,
    recorded: RecordedRuns,
    minutes_per_run: Option<f64>,
) -> RunAccounting {
    let observed = &pipeline.case.observed;
    account_runs(&RunAccountingInput {
        arming_order: &pipeline.case.arming_order,
        solo_run_prs: observed.solo_on_tip_failed.keys().copied().collect(),
        failed_solo_prs: observed
            .solo_on_tip_failed
            .iter()
            .filter_map(|(&pr, failed)| (!failed.is_empty()).then_some(pr))
            .collect(),
        recorded,
        batch_failed: !observed.batch_failed.is_empty(),
        retry: pipeline.decision.retry,
        deferred: outcome_kind_from_decision(&pipeline.decision) == FailureOutcomeKind::Defer,
        rejected: !pipeline.decision.reject.is_empty(),
        requires_target_confirmation: pipeline.case.arming_order.len() == 1
            && observed.repeat_failed,
        ranked_probe_budget: coalesce_engine::EngineConfig::default()
            .attribution
            .max_ranked_probes,
        minutes_per_run,
    })
}

fn row_from_pipeline(
    pipeline: &FailurePipelineResult,
    answer: &BatchBlameAnswer,
    meta: &FailureReplayMeta,
    config: &FailureReplayConfig,
    recorded: RecordedRuns,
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
    } else if !meta.accept_either_reject.is_empty() {
        reject.len() == 1
            && meta
                .accept_either_reject
                .iter()
                .any(|set| set.contains(&reject[0]))
            && land == expected_land
            && pipeline.decision.retry == answer.retry
    } else {
        reject == expected_reject
            && land == expected_land
            && pipeline.decision.retry == answer.retry
            && outcome == expected_outcome
    };
    let no_fix_violation = meta.no_fix && !reject.is_empty();
    let (breaker_rank, eliminated_true_breaker, expected_isolation_runs, expected_halving_runs) =
        graph_rank_metrics(pipeline, answer);
    let mut breaker_prs = if meta.no_fix {
        vec![]
    } else if answer.at_fault.is_empty() {
        expected_reject.clone()
    } else {
        answer.at_fault.clone()
    };
    breaker_prs.sort_unstable();
    breaker_prs.dedup();
    FailureReplayCaseRow {
        id: pipeline.case.id.clone(),
        outcome,
        reject,
        land,
        retry: pipeline.decision.retry,
        expected_reject,
        expected_land,
        expected_retry: answer.retry,
        breaker_prs,
        multi_pr: pipeline.case.arming_order.len() > 1,
        matches_answer: matches_answer && !no_fix_violation,
        expected_outcome,
        no_fix: meta.no_fix,
        no_fix_violation,
        error: None,
        breaker_rank,
        eliminated_true_breaker,
        expected_isolation_runs,
        expected_halving_runs,
        runs: runs_for_decision(
            pipeline,
            recorded,
            meta.ci_minutes_per_run.or(config.minutes_per_run),
        ),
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
    /// Tests reported as failures in the retry.
    #[serde(default)]
    retry_failed_tests: Vec<String>,
    /// Older overlays record a retry failure without its test IDs. It still costs a run.
    #[serde(default)]
    retry_failed: bool,
    /// Optional observed whole-run totals, separate from job status rows.
    batch_reruns: Option<u32>,
    solo_reruns: Option<u32>,
    target_runs: Option<u32>,
    #[serde(default)]
    target_passed_in_pr_order: Vec<String>,
    #[serde(default)]
    target_failed_in_pr_order: Vec<String>,
    /// Explicit target result from the production record.
    #[serde(default)]
    target: Option<TargetResult>,
}

/// Merge optional `log.txt` + `observed_depot.json` over `case.json` (production import).
fn overlay_production_observation(
    case_dir: &Path,
    workspace: &Path,
    case: &mut BatchBlameCase,
) -> Result<RecordedRuns, FailureReplayError> {
    let overlay_path = case_dir.join("observed_depot.json");
    let mut overlay: ProductionObservationOverlay = if overlay_path.is_file() {
        let text = fs::read_to_string(&overlay_path)?;
        serde_json::from_str(&text)?
    } else {
        ProductionObservationOverlay::default()
    };
    let log_path = case_dir.join("log.txt");
    let raw_log = fs::read_to_string(&log_path).unwrap_or_default();
    let log_text = coalesce_parser::strip_ansi(&raw_log);
    if log_path.is_file() || !overlay.jobs.is_empty() {
        if !log_text.is_empty() {
            case.observed.log_excerpt = log_text.to_string();
        }
        let observed = observed_from_depot_jobs(&overlay.jobs, &log_text);
        if !observed.batch_failed.is_empty() {
            case.observed.batch_failed = observed.batch_failed;
        }
        if let Some(d) = observed.deterministic {
            // Log-only overlay defaults to deterministic; keep explicit `case.json` flake signals.
            if !overlay.jobs.is_empty() || case.observed.deterministic.is_none() {
                case.observed.deterministic = Some(d);
            }
        }
    }
    if overlay.retry_passed {
        case.observed.deterministic = Some(false);
    }
    if !overlay.tip_failed_tests.is_empty() {
        case.observed.develop_failed = overlay.tip_failed_tests;
    }
    if let Some(target) = overlay.target {
        case.observed.target = target;
    }
    case.observed
        .target_passed_in_pr_order
        .extend(overlay.target_passed_in_pr_order);
    case.observed
        .target_failed_in_pr_order
        .extend(overlay.target_failed_in_pr_order);
    let index = file_index_for_case(workspace);
    let resolve = |id: &mut String| normalize_failure_id(workspace, &index, id);
    let observed = &mut case.observed;
    for failures in [
        &mut observed.batch_failed,
        &mut observed.develop_failed,
        &mut observed.target_passed,
        &mut observed.target_absent,
        &mut observed.target_passed_in_pr_order,
        &mut observed.target_failed_in_pr_order,
        &mut overlay.retry_failed_tests,
    ] {
        failures.iter_mut().for_each(resolve);
    }
    observed
        .solo_on_tip_failed
        .values_mut()
        .flatten()
        .for_each(resolve);
    overlay
        .jobs
        .iter_mut()
        .for_each(|job| resolve(&mut job.job_display_name));
    overlay_job_file(case_dir, "observed_jobs.json", case, resolve)?;
    overlay_job_file(case_dir, "tip_jobs.json", case, resolve)?;
    let observed = &case.observed;
    let ordinary_target_run = observed.target != TargetResult::Unknown
        || !observed.target_passed.is_empty()
        || !observed.develop_failed.is_empty();
    let ordered_target_run = !observed.target_passed_in_pr_order.is_empty()
        || !observed.target_failed_in_pr_order.is_empty();
    let recorded = RecordedRuns {
        batch_retries: overlay.batch_reruns.or_else(|| {
            (overlay.retry_passed || overlay.retry_failed || !overlay.retry_failed_tests.is_empty())
                .then_some(1)
        }),
        solo_retries: overlay.solo_reruns,
        target: overlay
            .target_runs
            .unwrap_or(u32::from(ordinary_target_run) + u32::from(ordered_target_run)),
    };
    let batch_failures = &case.observed.batch_failed;
    let matches_batch = |test: &String| batch_failures.iter().any(|failed| same_test(test, failed));
    let retry_repeated_test = overlay.retry_failed_tests.iter().any(|test| {
        matches_batch(test)
            || (overlay.retry_failed && recorded_job_test(test, batch_failures).is_some())
    });
    let repeat = RepeatEvidence {
        retry_repeated_test,
        job_repeated_test: job_repeated_test(&overlay.jobs, batch_failures),
        independent_solo_failed: case.arming_order.len() > 1
            && case
                .observed
                .solo_on_tip_failed
                .values()
                .flatten()
                .any(matches_batch),
    };
    if infra_log_may_classify_as_flake(overlay.retry_passed, repeat, &log_text) {
        case.observed.deterministic = Some(false);
    }
    if repeat.failed_twice() {
        case.observed.repeat_failed = true;
    }
    Ok(recorded)
}

/// Evidence that a failure happens again on a second, independent run.
#[derive(Clone, Copy, Debug, Default)]
struct RepeatEvidence {
    retry_repeated_test: bool,
    job_repeated_test: bool,
    /// A PR failed alone on the tip in a run separate from the batch (multi-PR batches only;
    /// in a one-PR batch the "solo" record is the batch run itself).
    independent_solo_failed: bool,
}

impl RepeatEvidence {
    fn failed_twice(self) -> bool {
        self.retry_repeated_test || self.job_repeated_test || self.independent_solo_failed
    }
}

/// Infra text in the log hints at a flake only when nothing shows the failure repeating.
/// A passing retry is a flake regardless; a double failure outranks any log string.
fn infra_log_may_classify_as_flake(
    retry_passed: bool,
    repeat: RepeatEvidence,
    log_text: &str,
) -> bool {
    if retry_passed {
        return true;
    }
    log_suggests_infrastructure_flake(log_text) && !repeat.failed_twice()
}

fn same_test(a: &str, b: &str) -> bool {
    if a != b {
        return false;
    }
    let reference = coalesce_parser::parse_failure_reference(a);
    if reference.kind == coalesce_parser::FailureKind::VitestTest {
        return true;
    }
    // Preserve compatibility with historical file-level records.
    let file = match a.split_once("::") {
        Some((file, node)) if !node.is_empty() => file,
        Some(_) => return false,
        None => a,
    };
    !file.starts_with("shard-") && has_test_source_extension(Path::new(file))
}

fn job_repeated_test(jobs: &[JobStatus], batch_failures: &[String]) -> bool {
    let mut seen = HashMap::new();
    for job in jobs {
        if job.job_id.is_empty()
            || job.job_key.is_empty()
            || !matches!(
                job.status.to_ascii_lowercase().as_str(),
                "failed" | "failure" | "error"
            )
        {
            continue;
        }
        let Some(test) = recorded_job_test(&job.job_display_name, batch_failures) else {
            continue;
        };
        let first = seen.entry((&job.job_key, test)).or_insert(&job.job_id);
        if *first != &job.job_id {
            return true;
        }
    }
    false
}

/// Older job attempts stored the Vitest file instead of the test selector.
fn recorded_job_test<'a>(attempt: &str, batch_failures: &'a [String]) -> Option<&'a str> {
    if let Some(exact) = batch_failures.iter().find(|test| same_test(attempt, test)) {
        return Some(exact);
    }
    use coalesce_parser::{parse_failure_reference, FailureKind};
    let file = parse_failure_reference(attempt);
    if file.kind != FailureKind::TestFile {
        return None;
    }
    let mut candidates = batch_failures.iter().filter(|test| {
        let reference = parse_failure_reference(test);
        reference.kind == FailureKind::VitestTest && reference.test_file == file.test_file
    });
    let test = candidates.next()?;
    candidates
        .all(|candidate| candidate == test)
        .then_some(test)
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
    resolve: impl Fn(&mut String),
) -> Result<(), FailureReplayError> {
    let path = case_dir.join(name);
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&path)?;
    let mut file: JobObservationFile = serde_json::from_str(&text).map_err(|e| {
        FailureReplayError::Corpus(format!("{}: invalid JSON overlay: {e}", path.display()))
    })?;
    file.jobs.iter_mut().for_each(|job| resolve(&mut job.name));
    file.tip_failed_tests.iter_mut().for_each(resolve);
    merge_job_observations(&mut case.observed, &file);
    merge_solo_from_job_records(&mut case.observed, &file, &case.arming_order);
    Ok(())
}

pub fn replay_failure_case(
    case_dir: &Path,
    config: &FailureReplayConfig,
) -> Result<FailureReplayCaseRow, FailureReplayError> {
    let case_json = fs::read_to_string(case_dir.join("case.json"))?;
    let mut case: BatchBlameCase = serde_json::from_str(&case_json)?;
    let tmp = tempfile::tempdir().map_err(FailureReplayError::Io)?;
    materialize_batch_tree(case_dir, &case, tmp.path())
        .map_err(|e| FailureReplayError::Corpus(e.to_string()))?;
    let recorded = overlay_production_observation(case_dir, tmp.path(), &mut case)?;
    prepare_fixture_case(case_dir, &mut case);
    let pipeline = run_failure_pipeline_on_case(tmp.path(), case)?;
    let answer_json = fs::read_to_string(answer_json_path(case_dir, config))?;
    let answer: BatchBlameAnswer = serde_json::from_str(&answer_json)?;
    let meta = load_replay_meta(case_dir);
    Ok(row_from_pipeline(
        &pipeline, &answer, &meta, config, recorded,
    ))
}

fn validate_answer_key_root(root: &Path, case_dirs: &[PathBuf]) -> Result<(), FailureReplayError> {
    if !root.is_dir() {
        return Err(FailureReplayError::Corpus(format!(
            "answer key root is not a directory: {}",
            root.display()
        )));
    }
    for case_dir in case_dirs {
        let id = case_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let override_path = root.join(&id).join("answer.json");
        if !override_path.is_file() {
            return Err(FailureReplayError::Corpus(format!(
                "answer key missing override for case {id}: {}",
                override_path.display()
            )));
        }
    }
    Ok(())
}

pub fn replay_failure_corpus(
    corpus: &Path,
    config: &FailureReplayConfig,
) -> Result<FailureReplayReport, FailureReplayError> {
    let case_dirs = discover_corpus_cases(corpus)?;
    if let Some(root) = &config.answer_key_root {
        validate_answer_key_root(root, &case_dirs)?;
    }
    let mut results = Vec::with_capacity(case_dirs.len());
    for case_dir in &case_dirs {
        match replay_failure_case(case_dir, config) {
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
                    breaker_prs: vec![],
                    multi_pr: false,
                    matches_answer: false,
                    expected_outcome: FailureOutcomeKind::Defer,
                    no_fix: false,
                    no_fix_violation: false,
                    error: Some(e.to_string()),
                    breaker_rank: None,
                    eliminated_true_breaker: false,
                    expected_isolation_runs: None,
                    expected_halving_runs: None,
                    runs: RunAccounting::default(),
                });
            }
        }
    }
    let passed = results.iter().filter(|r| r.matches_answer).count();
    let deferred_cases = results
        .iter()
        .filter(|r| r.outcome == FailureOutcomeKind::Defer)
        .count();
    let no_fix_violations = results.iter().filter(|r| r.no_fix_violation).count();
    let failed = results.len() - passed;
    let ranked_rows: Vec<_> = results
        .iter()
        .filter(|r| r.breaker_rank.is_some())
        .collect();
    let rank_scored_cases = ranked_rows.len();
    let rank_top1 = ranked_rows
        .iter()
        .filter(|r| r.breaker_rank == Some(1))
        .count();
    let rank_top3 = ranked_rows
        .iter()
        .filter(|r| r.breaker_rank.is_some_and(|n| n <= 3))
        .count();
    let rank_mean = if rank_scored_cases > 0 {
        let sum: usize = ranked_rows.iter().filter_map(|r| r.breaker_rank).sum();
        Some(sum as f64 / rank_scored_cases as f64)
    } else {
        None
    };
    let eliminated_true_breaker_cases =
        results.iter().filter(|r| r.eliminated_true_breaker).count();
    let scored: Vec<&RunAccounting> = results
        .iter()
        .filter(|r| r.error.is_none())
        .map(|r| &r.runs)
        .collect();
    let total_runs: u32 = scored.iter().map(|r| r.total_runs).sum();
    let mean_runs_per_decision =
        (!scored.is_empty()).then(|| f64::from(total_runs) / scored.len() as f64);
    let total_minutes: f64 = scored.iter().filter_map(|r| r.minutes).sum();
    let cases_without_minutes = scored.iter().filter(|r| r.minutes.is_none()).count();
    Ok(FailureReplayReport {
        identification: breaker_identification(results.iter()),
        multi_pr_identification: breaker_identification(results.iter().filter(|row| row.multi_pr)),
        corpus: corpus.display().to_string(),
        cases_run: results.len(),
        passed,
        failed,
        deferred_cases,
        no_fix_violations,
        rank_scored_cases,
        rank_top1,
        rank_top3,
        rank_mean,
        eliminated_true_breaker_cases,
        total_runs,
        mean_runs_per_decision,
        total_minutes,
        cases_without_minutes,
        results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFUSED: &str = "FAILED tests/t.py::t - ConnectionRefusedError: Connection refused";

    #[test]
    fn identification_counts_correct_and_wrong_names_and_uses_one_run_cost_per_case() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/github-issue-replay");
        let mut wrong = replay_failure_case(
            &root.join("15-one-pr-assertion-failed-twice"),
            &FailureReplayConfig::default(),
        )
        .unwrap();
        let correct = wrong.clone();
        let breaker = correct.breaker_prs[0];
        wrong.reject = vec![breaker + 1];
        wrong.land = vec![breaker];
        let summary = breaker_identification([&correct, &wrong].into_iter());
        assert_eq!(summary.real_breakers, 2);
        assert_eq!(summary.real_breakers_named, 1);
        assert_eq!(summary.wrong_prs_named, 1);
        assert_eq!(summary.breakers_landed, 1);
        assert_eq!(summary.cases_with_breaker_named, 1);
        assert_eq!(summary.mean_accounted_runs_to_name, Some(4.0));
    }

    #[test]
    fn infra_string_alone_suggests_flake() {
        assert!(infra_log_may_classify_as_flake(
            false,
            RepeatEvidence::default(),
            REFUSED
        ));
    }

    #[test]
    fn double_failure_outranks_infra_string() {
        let cases = [
            RepeatEvidence {
                retry_repeated_test: true,
                ..Default::default()
            },
            RepeatEvidence {
                job_repeated_test: true,
                ..Default::default()
            },
            RepeatEvidence {
                independent_solo_failed: true,
                ..Default::default()
            },
        ];
        for repeat in cases {
            assert!(
                !infra_log_may_classify_as_flake(false, repeat, REFUSED),
                "{repeat:?}"
            );
        }
    }

    #[test]
    fn job_failures_require_distinct_attempts_of_the_same_test_and_job() {
        let job = |id: &str, key: &str, test: &str| JobStatus {
            job_id: id.into(),
            job_key: key.into(),
            job_display_name: test.into(),
            status: "failed".into(),
        };
        let salt = "tests/test_probe.py::test_probe_salt";
        let light = "tests/test_probe.py::test_probe_light";
        let failures = [salt.into(), light.into()];
        let first = job("1", "pytest", salt);
        for unrelated in [
            first.clone(),
            job("2", "pytest", light),
            job("2", "pytest", "tests/test_probe.py::test_probe_salt[1]"),
            job("2", "workflow", salt),
            job("2", "pytest", "workflow"),
        ] {
            assert!(!job_repeated_test(&[first.clone(), unrelated], &failures));
        }
        assert!(job_repeated_test(
            &[first, job("2", "pytest", salt)],
            &failures
        ));
        let vitest_file = "tests/probe.test.ts";
        assert!(job_repeated_test(
            &[
                job("1", "vitest", vitest_file),
                job("2", "vitest", vitest_file)
            ],
            &[vitest_file.into()]
        ));
    }

    #[test]
    fn historical_vitest_job_attempts_match_one_named_failure_in_their_file() {
        let file = "tests/example.test.ts";
        let named = format!("{file} > suite > first");
        let other = format!("{file} > suite > second");
        let jobs = ["attempt-1", "attempt-2"].map(|id| JobStatus {
            job_id: id.into(),
            job_key: "vitest".into(),
            job_display_name: file.into(),
            status: "failed".into(),
        });

        assert!(job_repeated_test(&jobs, std::slice::from_ref(&named)));
        assert!(!job_repeated_test(&jobs, &[named, other]));
    }

    #[test]
    fn retry_must_name_a_test_from_the_original_failure() {
        let fixture = include_str!(
            "../../../tests/fixtures/github-issue-replay/15-one-pr-assertion-failed-twice/case.json"
        );
        let dir = tempfile::tempdir().unwrap();
        for (overlay, expected) in [
            (serde_json::json!({"retry_failed": true}), false),
            (
                serde_json::json!({"retry_failed_tests": ["tests/other.py::test_other"]}),
                false,
            ),
            (
                serde_json::json!({"retry_failed_tests": ["tests/test_probe.py::test_probe_salt"]}),
                true,
            ),
        ] {
            let mut case: BatchBlameCase = serde_json::from_str(fixture).unwrap();
            fs::write(dir.path().join("observed_depot.json"), overlay.to_string()).unwrap();
            let recorded =
                overlay_production_observation(dir.path(), dir.path(), &mut case).unwrap();
            assert_eq!(recorded.batch_retries, Some(1));
            assert_eq!(case.observed.repeat_failed, expected);
        }
    }

    #[test]
    fn recorded_repeats_match_vitest_cases_and_exclude_job_labels() {
        let fixture = include_str!(
            "../../../tests/fixtures/github-issue-replay/15-one-pr-assertion-failed-twice/case.json"
        );
        let dir = tempfile::tempdir().unwrap();
        let test = "tests/probe.test.ts > suite > check";
        let job_label = "unit (shard 1/4)";
        for (log, original, retry, repeated) in [
            (
                format!("\x1b[31m FAIL \x1b[0m {test}"),
                test,
                "tests/probe.test.ts::suite > check",
                true,
            ),
            (
                format!(" FAIL {test}"),
                test,
                "tests/probe.test.ts > suite > another check",
                false,
            ),
            (format!(" FAIL {test}"), test, "tests/probe.test.ts", false),
            (String::new(), job_label, job_label, false),
        ] {
            let mut case: BatchBlameCase = serde_json::from_str(fixture).unwrap();
            if log.is_empty() {
                case.observed.batch_failed = vec![original.into()];
            }
            fs::write(dir.path().join("log.txt"), log).unwrap();
            let overlay = serde_json::json!({"retry_failed_tests": [retry]});
            fs::write(dir.path().join("observed_depot.json"), overlay.to_string()).unwrap();
            overlay_production_observation(dir.path(), dir.path(), &mut case).unwrap();
            assert_eq!(case.observed.batch_failed, [original]);
            assert_eq!(case.observed.repeat_failed, repeated);
        }
    }

    #[test]
    fn confirmed_retry_with_only_a_vitest_file_matches_an_unambiguous_failure() {
        let fixture = include_str!(
            "../../../tests/fixtures/github-issue-replay/15-one-pr-assertion-failed-twice/case.json"
        );
        let dir = tempfile::tempdir().unwrap();
        let file = "tests/probe.test.ts";
        let first = format!(" FAIL {file} > suite > first");
        let second = format!(" FAIL {file} > suite > second");
        fs::write(
            dir.path().join("observed_depot.json"),
            serde_json::json!({"retry_failed": true, "retry_failed_tests": [file]}).to_string(),
        )
        .unwrap();
        for (log, expected) in [(first.clone(), true), (format!("{first}\n{second}"), false)] {
            let mut case: BatchBlameCase = serde_json::from_str(fixture).unwrap();
            fs::write(dir.path().join("log.txt"), log).unwrap();
            overlay_production_observation(dir.path(), dir.path(), &mut case).unwrap();
            assert_eq!(case.observed.repeat_failed, expected);
        }
    }

    #[test]
    fn passing_retry_is_a_flake_even_without_infra_text() {
        assert!(infra_log_may_classify_as_flake(
            true,
            RepeatEvidence::default(),
            "assert 1 == 2"
        ));
    }

    #[test]
    fn log_and_target_report_match_across_project_roots_without_losing_parameters() {
        let fixture = include_str!(
            "../../../tests/fixtures/github-issue-replay/15-one-pr-assertion-failed-twice/case.json"
        );
        let mut case: BatchBlameCase = serde_json::from_str(fixture).unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("app/tests")).unwrap();
        fs::write(
            dir.path().join("app/tests/test_probe.py"),
            "def test_probe_salt(): pass",
        )
        .unwrap();
        fs::write(
            dir.path().join("log.txt"),
            "FAILED tests/test_probe.py::test_probe_salt[rows[0] big] - failure",
        )
        .unwrap();
        fs::write(dir.path().join("observed_jobs.json"), r#"{"jobs":[{"name":"app/tests/test_probe.py::test_probe_salt","batch":"failed","tip":"passed"}]}"#).unwrap();
        overlay_production_observation(dir.path(), dir.path(), &mut case).unwrap();
        let expected = "app/tests/test_probe.py::test_probe_salt[rows[0] big]";
        assert_eq!(case.observed.batch_failed, [expected]);
        assert_eq!(case.observed.target_passed, [expected]);
    }

    #[test]
    fn no_infra_text_no_retry_is_not_a_flake() {
        assert!(!infra_log_may_classify_as_flake(
            false,
            RepeatEvidence::default(),
            "assert 1 == 2"
        ));
    }
}
