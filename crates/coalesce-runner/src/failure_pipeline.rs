//! Reconcile → classify → blame → evidence → decision (shadow-run #6–8, #11).

use coalesce_blame::{
    analyses_from_blame, apply_log_to_blame_ranks, base_fixture_files, blame_by_imports,
    classify_failure, decide_with_replay_rules, materialize_batch_tree, BatchBlameCase,
    BatchOutcomeDecision, BlameResult, FailureAnalysis, FailureClass,
};
use coalesce_parser::ParseError;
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
    pub blamed: Vec<BlameResult>,
    pub analyses: Vec<FailureAnalysis>,
    pub decision: BatchOutcomeDecision,
}

/// Classify, blame, and decide for an in-memory case against a workspace directory.
pub fn run_failure_pipeline_on_case(
    workspace: &Path,
    case: BatchBlameCase,
) -> Result<FailurePipelineResult, FailurePipelineError> {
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

    let blamed = match blame_by_imports(workspace, &case) {
        Ok(mut blamed) => {
            if !case.observed.log_excerpt.is_empty() {
                apply_log_to_blame_ranks(
                    workspace,
                    &case,
                    &mut blamed,
                    &case.observed.log_excerpt,
                )?;
            }
            blamed
        }
        Err(ParseError::SyntaxMessage(_)) | Err(ParseError::UnknownLanguage { .. }) => {
            let decision = BatchOutcomeDecision {
                reject: vec![],
                land: vec![],
                retry: false,
            };
            return Ok(FailurePipelineResult {
                case,
                classifications,
                blamed: vec![],
                analyses: vec![],
                decision,
            });
        }
        Err(e) => return Err(FailurePipelineError::Parse(e)),
    };
    let analyses = analyses_from_blame(&case, &blamed);
    let decision = decide_with_replay_rules(&case, &analyses, &blamed);

    Ok(FailurePipelineResult {
        case,
        classifications,
        blamed,
        analyses,
        decision,
    })
}

/// Load `case.json` + fixture tree: classify each signal, blame imports, infer culprits, decide.
pub fn run_failure_pipeline(
    fixture_root: &Path,
) -> Result<FailurePipelineResult, FailurePipelineError> {
    let case_json = std::fs::read_to_string(fixture_root.join("case.json"))?;
    let mut case: BatchBlameCase = serde_json::from_str(&case_json)?;
    case.base_fixture_files = base_fixture_files(fixture_root);
    let tmp = tempfile::tempdir()?;
    materialize_batch_tree(fixture_root, &case, tmp.path())?;
    run_failure_pipeline_on_case(tmp.path(), case)
}

pub fn journal_failure_pipeline(
    store: &crate::state_store::StateStore,
    batch: coalesce_engine::BatchId,
    pipeline: &FailurePipelineResult,
    reason: &str,
) -> Result<(), crate::state_store::StateStoreError> {
    use crate::state_store::JournalLine;

    for c in &pipeline.classifications {
        store.append_journal(&JournalLine {
            kind: "failure_classified".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "failed": c.failed,
                "class": format!("{:?}", c.class),
                "reason": reason,
            }),
        })?;
    }
    for row in &pipeline.blamed {
        store.append_journal(&JournalLine {
            kind: "graph_suspect_rank".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "failed": row.failure,
                "eliminated_prs": row.eliminated_prs,
                "suspects": row.rank_details.iter().map(|d| {
                    serde_json::json!({
                        "pr": d.pr,
                        "score": d.score,
                        "reasons": d.reasons,
                    })
                }).collect::<Vec<_>>(),
            }),
        })?;
    }
    for (i, analysis) in pipeline.analyses.iter().enumerate() {
        store.append_journal(&JournalLine {
            kind: "failure_analyzed".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "index": i,
                "cause": format!("{:?}", analysis.cause),
                "culprit_sets": analysis.culprit_sets,
            }),
        })?;
    }
    store.append_journal(&JournalLine {
        kind: "batch_outcome_decision".into(),
        detail: serde_json::json!({
            "batch": batch.0,
            "reject": pipeline.decision.reject,
            "land": pipeline.decision.land,
            "retry": pipeline.decision.retry,
        }),
    })?;
    Ok(())
}

/// Back-compat wrapper.
pub fn decide_batch_from_fixture(
    fixture_root: &Path,
) -> Result<(BatchBlameCase, BatchOutcomeDecision), FailurePipelineError> {
    let out = run_failure_pipeline(fixture_root)?;
    Ok((out.case, out.decision))
}
