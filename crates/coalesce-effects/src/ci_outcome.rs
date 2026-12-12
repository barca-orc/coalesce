//! Map CI poll + log fetch → `EngineEvent`s (orchestration only; connectors supply ports).

use crate::attribution_build::{build_failure_attribution, FailureAttributionInput};
use crate::ci::{CiPort, CiRunId, CiStatus};
use crate::ci_log::{CiLogPort, RawCiLog};
use coalesce_attribution::{CulpritBelief, LogOddsEvidence};
use coalesce_engine::{BatchId, CiFailureKind, EngineEvent, PullRequestId, Revision};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::EffectsError;

/// Context needed when a batch fails so attribution can run without further host calls.
#[derive(Clone, Debug, Default)]
pub struct BatchFailureContext {
    pub suspect_prs: Vec<PullRequestId>,
    pub file_owner: BTreeMap<PathBuf, u64>,
    pub import_implicated: Vec<u64>,
    pub log_evidence_config: coalesce_blame::LogEvidenceConfig,
}

impl BatchFailureContext {
    pub fn suspect_ids(&self) -> Vec<u64> {
        self.suspect_prs.iter().map(|p| p.0).collect()
    }
}

/// Poll CI; on failure optionally pull logs and attach attribution fields.
pub async fn ci_failure_events<C, L>(
    ci: &C,
    logs: &L,
    batch: BatchId,
    _revision: Revision,
    run: &CiRunId,
    kind: CiFailureKind,
    ctx: Option<BatchFailureContext>,
) -> Result<Vec<EngineEvent>, EffectsError>
where
    C: CiPort + ?Sized,
    L: CiLogPort + ?Sized,
{
    let status = ci.poll_until_complete(run).await?;
    Ok(match status {
        CiStatus::Passed => vec![EngineEvent::BatchCiPassed { batch }],
        CiStatus::Failed { reason } | CiStatus::Cancelled { reason } => {
            vec![failed_event(batch, reason, kind, logs, run, ctx).await?]
        }
        CiStatus::Transient { reason } => {
            vec![EngineEvent::BatchCiFailed {
                batch,
                reason,
                kind: CiFailureKind::Transient,
                culprit_belief: None,
                failure_evidence: None,
            }]
        }
    })
}

async fn failed_event<L: CiLogPort + ?Sized>(
    batch: BatchId,
    reason: String,
    kind: CiFailureKind,
    logs: &L,
    run: &CiRunId,
    ctx: Option<BatchFailureContext>,
) -> Result<EngineEvent, EffectsError> {
    let (culprit_belief, failure_evidence) = if let Some(ctx) = ctx {
        let log = match logs.fetch_run_log(run).await {
            Ok(log) => log,
            Err(_) => logs.fetch_batch_log(batch).await?,
        };
        attribution_fields(&ctx, log)
    } else {
        (None, None)
    };
    Ok(EngineEvent::BatchCiFailed {
        batch,
        reason,
        kind,
        culprit_belief,
        failure_evidence,
    })
}

fn attribution_fields(
    ctx: &BatchFailureContext,
    log: RawCiLog,
) -> (Option<CulpritBelief>, Option<LogOddsEvidence>) {
    let input = FailureAttributionInput {
        suspect_prs: ctx.suspect_ids(),
        file_owner: ctx.file_owner.clone(),
        import_implicated: ctx.import_implicated.clone(),
        ci_log: log,
        log_evidence_config: ctx.log_evidence_config.clone(),
    };
    let bundle = build_failure_attribution(&input);
    (
        Some(bundle.belief),
        Some(bundle.failure_evidence),
    )
}