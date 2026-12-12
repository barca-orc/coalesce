//! Reconcile → classify → blame → evidence → decision (shadow-run #6–8, #11).

use coalesce_blame::{
    analyze_batch_from_blame, blame_by_imports, classify_failure, decide_batch_outcome,
    materialize_batch_tree, BatchBlameCase, BatchOutcomeDecision, FailureAnalysis, FailureClass,
};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FailurePipelineError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("parse: {0}")]
    Parse(#[from] coalesce_parser::ParseError),
}

#[derive(Clone, Debug)]
pub struct FailureClassification {
    pub failed: String,
    pub class: FailureClass,
}

#[derive(Debug)]
pub struct FailurePipelineResult {
    pub case: BatchBlameCase,
    pub classifications: Vec<FailureClassification>,
    pub analyses: Vec<FailureAnalysis>,
    pub decision: BatchOutcomeDecision,
}

/// Load `case.json` + fixture tree: classify each signal, blame imports, infer culprits, decide.
pub fn run_failure_pipeline(fixture_root: &Path) -> Result<FailurePipelineResult, FailurePipelineError> {
    let case_json = std::fs::read_to_string(fixture_root.join("case.json"))?;
    let case: BatchBlameCase = serde_json::from_str(&case_json)?;

    let retry_passed = (case.observed.deterministic == Some(false)).then_some(true);
    let classifications: Vec<FailureClassification> = case
        .observed
        .batch_failed
        .iter()
        .map(|failed| {
            let signal = case.observed.classify_signal(failed, retry_passed);
            let class = classify_failure(&signal);
            FailureClassification {
                failed: failed.clone(),
                class,
            }
        })
        .collect();

    let tmp = tempfile::tempdir()?;
    materialize_batch_tree(fixture_root, &case, tmp.path())?;
    let blamed = blame_by_imports(tmp.path(), &case)?;
    let analyses = analyze_batch_from_blame(&case, &blamed);
    let decision = decide_batch_outcome(&case.arming_order, &analyses);

    Ok(FailurePipelineResult {
        case,
        classifications,
        analyses,
        decision,
    })
}

/// Back-compat wrapper.
pub fn decide_batch_from_fixture(
    fixture_root: &Path,
) -> Result<(BatchBlameCase, BatchOutcomeDecision), FailurePipelineError> {
    let out = run_failure_pipeline(fixture_root)?;
    Ok((out.case, out.decision))
}