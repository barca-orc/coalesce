use crate::ids::{BatchId, PullRequestId, Revision};
use crate::machine::CiFailureKind;
use coalesce_attribution::{CulpritBelief, LogOddsEvidence};
use serde::{Deserialize, Serialize};

/// Inputs to the engine. Effect adapters translate webhooks / polls into these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EngineEvent {
    HostDependencyCycles {
        cycles: Vec<Vec<PullRequestId>>,
        updated_dependencies: Vec<(PullRequestId, Vec<PullRequestId>)>,
    },
    Enqueue {
        pr: PullRequestId,
        #[serde(default)]
        priority: u32,
        #[serde(default)]
        integration_deferred: bool,
        #[serde(default = "default_true")]
        prerequisites_met: bool,
        #[serde(default)]
        depends_on: Vec<PullRequestId>,
        #[serde(default)]
        lane: String,
        #[serde(default)]
        arm_generation: u32,
        #[serde(default)]
        max_batch_size_override: Option<usize>,
    },
    /// PR became eligible after checks / approval (catalog #1).
    PrerequisitesMet {
        pr: PullRequestId,
    },
    /// Start CI on the current forming batch even if below `max_batch_size`.
    FlushBatchFormation,
    /// Effects timer fired while waiting for more PRs to fill a batch (catalog #17–18).
    FormationDeadlineElapsed {
        /// When true, flush even below `min_batch_size`.
        #[serde(default)]
        force_partial: bool,
    },
    /// Speculative merge tree could not include `drop_pr`; later PR stays queued (catalog #22).
    BatchTreeConflict {
        batch: BatchId,
        drop_pr: PullRequestId,
        reason: String,
    },
    /// VCS applied earlier PRs and `drop_pr` is empty (catalog #23).
    BatchRevisionEmpty {
        batch: BatchId,
        drop_pr: PullRequestId,
        reason: String,
    },
    /// Blame chose flake retry while bisect had started; reopen batch CI (catalog flake+bisect).
    BatchFlakeRetry {
        batch: BatchId,
    },
    Dequeue {
        pr: PullRequestId,
        reason: String,
    },
    /// A PR held for target validation received a new head.
    HeldPullRequestUpdated {
        pr: PullRequestId,
    },
    /// Move `pr` to sit immediately before `before` (catalog #15).
    ReorderQueue {
        pr: PullRequestId,
        before: PullRequestId,
    },
    /// Effect layer finished creating the speculative merge revision.
    BatchRevisionReady {
        batch: BatchId,
        revision: Revision,
    },
    BatchCiPassed {
        batch: BatchId,
    },
    BatchCiFailed {
        batch: BatchId,
        reason: String,
        #[serde(default)]
        kind: CiFailureKind,
        /// Optional prior from effects (parser scores, history). Uniform when absent.
        #[serde(default)]
        culprit_belief: Option<CulpritBelief>,
        /// Log-odds evidence applied before planning (e.g. failed tests ↔ changed files).
        #[serde(default)]
        failure_evidence: Option<LogOddsEvidence>,
    },
    /// Target-tip CI finished after [`EngineCommand::RunTipChecks`].
    TipValidationComplete {
        batch: BatchId,
        #[serde(default)]
        batch_failed: Vec<String>,
        #[serde(default)]
        tip_failed: Vec<String>,
    },
    /// The target run gave no usable result (failed with no test names, cancelled, or not
    /// finished in time): nobody is evicted, and the PR waits for the target to change.
    TipValidationUnknown {
        batch: BatchId,
        #[serde(default)]
        reason: String,
    },
    /// The target moved before validation finished. Recheck the target with the existing isolated evidence.
    TipValidationStale {
        batch: BatchId,
    },
    /// Isolated evidence could not safely be validated after a target move.
    TipValidationExhausted {
        batch: BatchId,
        reason: String,
    },
    /// Ordered target evidence was unavailable or reproduced the failure.
    OrderValidationHeld {
        batch: BatchId,
    },
    /// Release a hold for its one scheduled ordinary rerun.
    RetryAfterOrderHold {
        pr: PullRequestId,
    },
    /// A recurring flake in an isolated batch needs review.
    BatchFlakeHeld {
        batch: BatchId,
        reason: String,
    },
    /// A target-only health check is due. The holds stay in place while it runs.
    TargetRecheckDue,
    /// Completion of a target-only health check. Only a pass releases target holds.
    TargetHealthChecked {
        revision: Revision,
        passed: bool,
    },
    /// CI never reported before deadline (catalog #28).
    BatchCiTimedOut {
        batch: BatchId,
        reason: String,
    },
    MergeSucceeded {
        pr: PullRequestId,
    },
    MergeFailed {
        pr: PullRequestId,
        reason: String,
    },
    /// Target branch moved forward (e.g. external merge); engine may rebase batches.
    TargetBranchAdvanced {
        revision: Revision,
        #[serde(default)]
        force: bool,
    },
    /// Host reports default-branch health (catalog #41 — zip 09 red base).
    TargetBranchHealth {
        #[serde(default)]
        red: bool,
    },
    /// Clear halt after repeated batch failures (catalog #48).
    ResumeQueue,
    /// When true, batches may test but must not merge (catalog #61–62, #63).
    SetLandFreeze {
        frozen: bool,
        #[serde(default)]
        merge_priority_gte: Option<u32>,
        #[serde(default)]
        land_without_retest: bool,
    },
    /// When false, pause new batches and CI retries (catalog #67).
    SetCiAvailable {
        available: bool,
    },
}

fn default_true() -> bool {
    true
}
