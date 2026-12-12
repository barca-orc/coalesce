//! Reconcile-classifier-decision path for a failed batch (prototype harness).

use coalesce_blame::{
    analyze_batch_from_blame, blame_by_imports, decide_batch_outcome, materialize_batch_tree,
    BatchBlameCase, BatchOutcomeDecision,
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

/// Load `case.json` + fixture tree at `fixture_root`, run import blame, infer culprits, decide.
pub fn decide_batch_from_fixture(
    fixture_root: &Path,
) -> Result<(BatchBlameCase, BatchOutcomeDecision), FailurePipelineError> {
    let case_json = std::fs::read_to_string(fixture_root.join("case.json"))?;
    let case: BatchBlameCase = serde_json::from_str(&case_json)?;
    let tmp = tempfile::tempdir()?;
    materialize_batch_tree(fixture_root, &case, tmp.path())?;
    let blamed = blame_by_imports(tmp.path(), &case)?;
    let analyses = analyze_batch_from_blame(&case, &blamed);
    let decision = decide_batch_outcome(&case.arming_order, &analyses);
    Ok((case, decision))
}
