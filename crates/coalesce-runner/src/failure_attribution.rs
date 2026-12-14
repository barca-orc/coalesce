//! Build engine `culprit_belief` from GitHub diffs, import graphs, and CI logs.

use crate::parser_registry::infer_blame_language;
use coalesce_blame::{blame_by_imports, file_to_pr_map, BatchBlameCase, ObservedFailures};
use coalesce_connectors::ObservedCiFailure;
use coalesce_effects::{
    build_failure_attribution, FailureAttributionBundle, FailureAttributionInput, PullRequestPort,
    RawCiLog,
};
use coalesce_engine::{BatchId, CiFailureKind, EngineEvent, EngineSnapshot};
use coalesce_parser::WorkspaceRoot;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum FailureAttributionError {
    #[error("effects: {0}")]
    Effects(#[from] coalesce_effects::EffectsError),
    #[error("parse: {0}")]
    Parse(#[from] coalesce_parser::ParseError),
}

pub async fn build_blame_case_for_batch<P: PullRequestPort + ?Sized>(
    pr_port: &P,
    snapshot: &EngineSnapshot,
    batch: BatchId,
    observed: &ObservedCiFailure,
    tip_failed_tests: &[String],
    workspace: Option<&Path>,
) -> Result<BatchBlameCase, FailureAttributionError> {
    let batch_row = snapshot
        .batches
        .iter()
        .find(|b| b.id == batch)
        .ok_or_else(|| {
            FailureAttributionError::Effects(coalesce_effects::EffectsError::Ci(format!(
                "unknown batch {}",
                batch.0
            )))
        })?;
    let arming_order: Vec<u64> = batch_row.pull_requests.iter().map(|p| p.0).collect();
    let language = workspace
        .and_then(|w| infer_blame_language(&WorkspaceRoot(w.to_path_buf())))
        .unwrap_or_default();
    let mut prs = Vec::with_capacity(arming_order.len());
    for pr in &batch_row.pull_requests {
        let changed = pr_port.changed_files(*pr).await?;
        prs.push(coalesce_blame::PullRequestMeta {
            number: pr.0,
            title: String::new(),
            changed_files: changed.paths.clone(),
        });
    }
    Ok(BatchBlameCase {
        id: format!("live-batch-{}", batch.0),
        language,
        summary: String::new(),
        arming_order,
        prs,
        observed: ObservedFailures {
            batch_failed: observed.batch_failed.clone(),
            develop_failed: if tip_failed_tests.is_empty() {
                observed.develop_failed.clone()
            } else {
                tip_failed_tests.to_vec()
            },
            deterministic: observed.deterministic,
            log_excerpt: observed.log_excerpt.clone(),
            ..ObservedFailures::default()
        },
        materialize: Default::default(),
        base_fixture_files: Default::default(),
        file_changes: Default::default(),
    })
}

fn import_implicated_prs(workspace: &Path, case: &BatchBlameCase) -> Vec<u64> {
    if case.language.is_empty() {
        return Vec::new();
    }
    let Ok(blamed) = blame_by_imports(workspace, case) else {
        return Vec::new();
    };
    let mut set = BTreeSet::new();
    for row in blamed {
        set.extend(row.implicated_prs);
    }
    set.into_iter().collect()
}

/// Parser + log evidence → posterior belief for `BatchCiFailed`.
pub async fn attribution_bundle_for_batch<P: PullRequestPort + ?Sized>(
    pr_port: &P,
    snapshot: &EngineSnapshot,
    batch: BatchId,
    observed: &ObservedCiFailure,
    tip_failed_tests: &[String],
    log_text: &str,
    workspace: &Path,
) -> Result<Option<FailureAttributionBundle>, FailureAttributionError> {
    let case = build_blame_case_for_batch(
        pr_port,
        snapshot,
        batch,
        observed,
        tip_failed_tests,
        Some(workspace),
    )
    .await?;
    let file_owner = file_to_pr_map(&case);
    let import_implicated = import_implicated_prs(workspace, &case);
    let suspect_prs: Vec<u64> = case.arming_order.clone();
    if suspect_prs.is_empty() {
        return Ok(None);
    }
    let input = FailureAttributionInput {
        suspect_prs,
        file_owner,
        import_implicated,
        ci_log: RawCiLog::from_text(log_text),
        log_evidence_config: coalesce_blame::LogEvidenceConfig::default(),
    };
    Ok(Some(build_failure_attribution(&input)))
}

pub fn batch_ci_failed_with_attribution(
    batch: BatchId,
    reason: String,
    kind: CiFailureKind,
    bundle: &FailureAttributionBundle,
) -> EngineEvent {
    EngineEvent::BatchCiFailed {
        batch,
        reason,
        kind,
        culprit_belief: Some(bundle.belief.clone()),
        failure_evidence: Some(bundle.failure_evidence.clone()),
    }
}

pub fn merge_attribution_into_failed(
    event: EngineEvent,
    bundle: &FailureAttributionBundle,
) -> EngineEvent {
    match event {
        EngineEvent::BatchCiFailed {
            batch,
            reason,
            kind,
            ..
        } => batch_ci_failed_with_attribution(batch, reason, kind, bundle),
        other => other,
    }
}
