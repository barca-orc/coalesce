//! Build engine `culprit_belief` from GitHub diffs, import graphs, and CI logs.

use crate::parser_registry::infer_blame_language;
use coalesce_attribution::{CulpritBelief, CulpritSupport, LogOddsEvidence};
use coalesce_blame::{
    blame_by_imports, file_change_from_patch, file_to_pr_map, BatchBlameCase, BlameResult,
    ObservedFailures,
};
use coalesce_connectors::ObservedCiFailure;
use coalesce_effects::{
    build_failure_attribution, FailureAttributionBundle, FailureAttributionInput, PullRequestPort,
    RawCiLog,
};
use coalesce_engine::{BatchId, CiFailureKind, EngineEvent, EngineSnapshot};
use coalesce_parser::WorkspaceRoot;
use std::collections::BTreeMap;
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
    let mut file_changes = BTreeMap::new();
    for pr in &batch_row.pull_requests {
        let diff = pr_port.diff(*pr).await?;
        file_changes.insert(
            pr.0,
            diff.patches
                .into_iter()
                .filter_map(|(path, patch)| Some((path, file_change_from_patch(&patch)?)))
                .collect(),
        );
        prs.push(coalesce_blame::PullRequestMeta {
            number: pr.0,
            title: String::new(),
            changed_files: diff.changed_files.paths,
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
        file_changes,
    })
}

fn graph_probe_belief(suspects: &[u64], blamed: &[BlameResult]) -> Option<CulpritBelief> {
    // Rank across every failure, so a PR cleared for one test can still explain another.
    let mut rank_votes = BTreeMap::new();
    for row in blamed {
        for (rank, detail) in row.rank_details.iter().enumerate() {
            if detail.score > 0.0 {
                *rank_votes.entry(detail.pr).or_insert(0.0) += 1.0 / (rank + 1) as f64;
            }
        }
    }
    if rank_votes.is_empty() {
        return None;
    }
    let mut order = suspects.to_vec();
    order.sort_by(|a, b| {
        rank_votes
            .get(b)
            .copied()
            .unwrap_or(0.0)
            .total_cmp(&rank_votes.get(a).copied().unwrap_or(0.0))
    });
    // Keep every candidate eligible for the existing bounded fallback.
    let weights: BTreeMap<_, _> = order
        .into_iter()
        .enumerate()
        .map(|(rank, pr)| (pr, 1.0 / ((rank + 1) as f64).powi(2)))
        .collect();
    let scores: Vec<_> = suspects.iter().map(|pr| weights[pr]).collect();
    Some(CulpritBelief::with_scores(
        suspects,
        &scores,
        CulpritSupport::Solo,
    ))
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
    let mut case = build_blame_case_for_batch(
        pr_port,
        snapshot,
        batch,
        observed,
        tip_failed_tests,
        Some(workspace),
    )
    .await?;
    if case.observed.log_excerpt.is_empty() {
        case.observed.log_excerpt = log_text.to_owned();
    }
    let file_owner = file_to_pr_map(&case);
    let suspect_prs: Vec<u64> = case.arming_order.clone();
    if suspect_prs.is_empty() {
        return Ok(None);
    }
    if let Ok(blamed) = blame_by_imports(workspace, &case) {
        if let Some(belief) = graph_probe_belief(&suspect_prs, &blamed) {
            return Ok(Some(FailureAttributionBundle {
                belief,
                // The graph rank already includes log evidence.
                failure_evidence: LogOddsEvidence::empty(),
            }));
        }
    }
    let input = FailureAttributionInput {
        suspect_prs,
        file_owner,
        import_implicated: vec![],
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

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_engine::{Engine, EngineCommand, EngineConfig, PullRequestId, Revision};

    #[test]
    fn graph_ranks_the_linked_pr_first_and_retains_unrelated_prs_for_fallback() {
        let temp = tempfile::tempdir().unwrap();
        for (file, source) in [
            (
                "test_checkout.py",
                "from checkout import total\n\ndef test_total():\n    assert total() == 1\n",
            ),
            (
                "checkout.py",
                "from prices import price\n\ndef total():\n    return price()\n",
            ),
            ("prices.py", "def price():\n    return 2\n"),
            ("unrelated.py", "def label():\n    return 'store'\n"),
        ] {
            std::fs::write(temp.path().join(file), source).unwrap();
        }
        let case: BatchBlameCase = serde_json::from_value(serde_json::json!({
            "id": "live-probe-order",
            "language": "python",
            "arming_order": [1, 2, 3],
            "prs": [
                {"number": 1, "changed_files": ["unrelated.py"]},
                {"number": 2, "changed_files": ["prices.py"]},
                {"number": 3, "changed_files": ["test_checkout.py"]}
            ],
            "observed": {"batch_failed": ["test_checkout.py::test_total"]}
        }))
        .unwrap();
        let blamed = blame_by_imports(temp.path(), &case).unwrap();
        assert_eq!(blamed[0].eliminated_prs, [1]);
        let belief = graph_probe_belief(&case.arming_order, &blamed).unwrap();
        assert_eq!(belief.order, [1, 2, 3]);
        assert!(belief.score(3) > belief.score(2) && belief.score(2) > belief.score(1));
        assert!(belief.score(1) > 0.0);
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 3,
            solo_unknown_tip_validation: true,
            ..EngineConfig::default()
        });
        for number in case.arming_order {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(number),
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
        }
        let batch = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: Revision("batch".into()),
            })
            .unwrap();
        let step = engine
            .step(batch_ci_failed_with_attribution(
                batch,
                "test failed".into(),
                CiFailureKind::Unknown,
                &FailureAttributionBundle {
                    belief,
                    failure_evidence: LogOddsEvidence::empty(),
                },
            ))
            .unwrap();
        assert!(step.commands.iter().any(|command| matches!(command,
            EngineCommand::StartBatch { pull_requests, .. } if pull_requests == &[PullRequestId(3)]
        )));
        assert!(!step
            .commands
            .iter()
            .any(|command| matches!(command, EngineCommand::NotifyEvicted { .. })));
    }
}
