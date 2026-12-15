use crate::attribution::{replan_after_probe_pass, resolve_batch_failure_with_attribution};
use crate::bisect::{bisect_pass_key, BisectState};
use crate::deps::{
    batch_dependencies_satisfied, dependencies_ready_for_pending, evicted_dependency,
    stack_dependencies_satisfied, transitive_dependents, would_create_cycle,
};
use crate::error::EngineError;
use crate::event::EngineEvent;
use crate::ids::{BatchId, PullRequestId, Revision};
use crate::machine::{BatchFailureAction, BatchFailurePolicy, CiFailureKind};
use crate::queue::{Batch, BatchStatus, QueueItem, QueueItemStatus};
use coalesce_attribution::{observe_probe_fail, observe_probe_pass, AttributionConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

fn pytest_node_ids_equal(a: &str, b: &str) -> bool {
    fn pytest_base_id(node_id: &str) -> &str {
        if node_id
            .split("::")
            .next()
            .is_some_and(|file| file.contains(" > "))
        {
            return node_id;
        }
        let Some(open) = node_id.rfind('[') else {
            return node_id;
        };
        let probe = node_id.rfind("::").unwrap_or(0);
        if node_id.ends_with(']') && open > probe {
            &node_id[..open]
        } else {
            node_id
        }
    }
    if a == b {
        return true;
    }
    let a_param = pytest_base_id(a).len() < a.len();
    let b_param = pytest_base_id(b).len() < b.len();
    if a_param && b_param {
        return false;
    }
    if a_param != b_param {
        return pytest_base_id(a) == pytest_base_id(b);
    }
    false
}

fn dedupe_pull_requests(prs: Vec<PullRequestId>) -> Vec<PullRequestId> {
    let mut seen = HashSet::new();
    prs.into_iter().filter(|p| seen.insert(*p)).collect()
}

/// Commands for the effect layer to execute after an engine step.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EngineCommand {
    StartBatch {
        batch: BatchId,
        /// Merge stack (including parallel speculative base PRs).
        pull_requests: Vec<PullRequestId>,
        /// Target branch tip the host must build on (A14 — land-before-next-tree).
        base_revision: Revision,
    },
    RunCi {
        batch: BatchId,
        revision: crate::ids::Revision,
    },
    /// Re-run failed jobs on target-branch tip only (single-PR blame; feeds `develop_failed`).
    RunTipChecks {
        batch: BatchId,
        base_revision: Revision,
    },
    /// Land the revision that batch CI already tested (catalog #25); not a bare PR merge.
    LandTestedRevision {
        batch: BatchId,
        revision: crate::ids::Revision,
        pull_requests: Vec<PullRequestId>,
    },
    NotifyEvicted {
        pr: PullRequestId,
        reason: String,
    },
    /// User-visible queue message without disarm (e.g. tree conflict re-queue).
    NotifyUser {
        pr: PullRequestId,
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineConfig {
    /// Maximum PRs merged together in one speculative revision.
    pub max_batch_size: usize,
    /// Maximum batches testing concurrently (placeholder for parallel CI).
    pub max_parallel_batches: usize,
    pub batch_failure_policy: BatchFailurePolicy,
    /// CI attempts per batch revision before a `Transient` failure becomes `Unknown`.
    pub max_ci_attempts: u32,
    /// Halt new batches after this many consecutive failure outcomes (0 = off, catalog #48).
    pub max_consecutive_batch_failures: u32,
    /// Successor batches to wait on before bisecting a failed group (`catalog #45`, 0 = off).
    pub pending_failure_depth: u32,
    /// Wait for at least this many PRs before a formation deadline flush (catalog #18).
    pub min_batch_size: usize,
    /// Bisect probes may run on separate CI slots (catalog #44).
    pub max_parallel_bisect_batches: usize,
    /// When a parallel batch fails, invalidate later testing batches (catalog #31).
    pub invalidate_parallel_behind_on_failure: bool,
    /// High-priority enqueue cancels in-flight lower-priority testing (catalog #12).
    pub hotfix_preempts_testing: bool,
    pub hotfix_priority_threshold: u32,
    /// Block `Enqueue` after eviction unless `arm_generation` increases (catalog #47).
    pub block_reenqueue_without_new_arm: bool,
    /// Score-driven bisect and eviction thresholds (`docs/engine-assumptions.md` A8′).
    #[serde(default)]
    pub attribution: AttributionConfig,
    /// On a one-PR batch with unknown CI failure, run target-tip checks before evicting.
    #[serde(default)]
    pub solo_unknown_tip_validation: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_batch_size: 5,
            max_parallel_batches: 1,
            batch_failure_policy: BatchFailurePolicy::default(),
            max_ci_attempts: 1,
            max_consecutive_batch_failures: 0,
            pending_failure_depth: 0,
            min_batch_size: 1,
            max_parallel_bisect_batches: 1,
            invalidate_parallel_behind_on_failure: true,
            hotfix_preempts_testing: false,
            hotfix_priority_threshold: 100,
            block_reenqueue_without_new_arm: false,
            attribution: AttributionConfig::default(),
            solo_unknown_tip_validation: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub config: EngineConfig,
    pub queue: Vec<QueueItem>,
    pub batches: Vec<Batch>,
    /// Segments waiting to be probed after the current bisect branch passes.
    pub bisect_segments: VecDeque<Vec<PullRequestId>>,
    /// Bisect defer segments for batches unrelated to `bisect.session` (parallel batch failure).
    #[serde(default)]
    pub foreign_bisect_segments: VecDeque<Vec<PullRequestId>>,
    pub bisect: BisectState,
    ci_attempts: std::collections::BTreeMap<BatchId, u32>,
    consecutive_batch_failures: u32,
    pub land_frozen: bool,
    /// Merge allowed during freeze when `PR.priority >= this` (catalog #62).
    pub land_freeze_merge_priority_gte: Option<u32>,
    pub ci_available: bool,
    pub queue_halted: bool,
    /// When true, batch CI failures must not evict queued PRs (catalog #41).
    #[serde(default)]
    pub target_branch_red: bool,
    /// Target revision on which the target was seen red; the halt lifts only once it moves.
    #[serde(default)]
    pub target_red_revision: Option<Revision>,
    /// PRs that failed alone and wait for the target run on the same tests; held, not retested.
    #[serde(default)]
    pub awaiting_target_run: BTreeSet<PullRequestId>,
    /// Number of target-only restarts for the same isolated evidence.
    #[serde(default)]
    target_validation_restarts: std::collections::BTreeMap<BatchId, u8>,
    /// Validation exhausted its target-only retries and needs a new PR head.
    #[serde(default)]
    pub target_validation_held: BTreeSet<PullRequestId>,
    /// Isolated batches with a failure whose same-tree confirmation is still in progress.
    #[serde(default)]
    confirming_isolated_failures: BTreeSet<BatchId>,
    /// Running batches whose dependency declarations changed after dispatch.
    #[serde(default)]
    dependency_edited_batches: BTreeSet<BatchId>,
    /// PRs whose target run showed the target red; held until the target revision changes.
    #[serde(default)]
    pub held_until_target_moves: BTreeSet<PullRequestId>,
    /// Recurring flakes remain held until the PR head changes or the PR is closed.
    #[serde(default)]
    pub flake_held: BTreeSet<PullRequestId>,
    /// Unresolved interactions wait for a PR change or explicit queue action.
    #[serde(default)]
    pub interaction_held: BTreeSet<PullRequestId>,
    #[serde(default)]
    pub order_held: BTreeSet<PullRequestId>,
    #[serde(default)]
    pub dependency_cycles: Vec<Vec<PullRequestId>>,
    /// Target revision our own target run found red. On it, a host "green" report (which may
    /// mean no data) does not lift the halt, and no further target run is started.
    #[serde(default)]
    pub target_red_by_run: Option<Revision>,
    pub target_head_revision: crate::ids::Revision,
    pub last_tested_target_revision: Option<crate::ids::Revision>,
    /// Revision last CI-tested per batch (for flake retry after bisect).
    #[serde(default)]
    pub last_batch_test_revision: std::collections::BTreeMap<BatchId, crate::ids::Revision>,
    /// PRs from a dispatched `LandTestedRevision` not yet `MergeSucceeded` (adapter A14).
    #[serde(default)]
    pub land_merge_pending: Vec<PullRequestId>,
    /// Tree-conflict user messages already sent (one comment per PR per episode).
    #[serde(default)]
    pub tree_conflict_notified: HashSet<PullRequestId>,
    next_batch_id: u32,
}

impl Default for EngineSnapshot {
    fn default() -> Self {
        Self {
            config: EngineConfig::default(),
            queue: Vec::new(),
            batches: Vec::new(),
            bisect_segments: VecDeque::new(),
            foreign_bisect_segments: VecDeque::new(),
            bisect: BisectState::default(),
            ci_attempts: std::collections::BTreeMap::new(),
            consecutive_batch_failures: 0,
            land_frozen: false,
            land_freeze_merge_priority_gte: None,
            ci_available: true,
            queue_halted: false,
            target_branch_red: false,
            target_red_revision: None,
            awaiting_target_run: BTreeSet::new(),
            target_validation_restarts: Default::default(),
            target_validation_held: BTreeSet::new(),
            confirming_isolated_failures: BTreeSet::new(),
            dependency_edited_batches: BTreeSet::new(),
            held_until_target_moves: BTreeSet::new(),
            flake_held: BTreeSet::new(),
            interaction_held: BTreeSet::new(),
            order_held: BTreeSet::new(),
            dependency_cycles: Vec::new(),
            target_red_by_run: None,
            target_head_revision: crate::ids::Revision("develop".into()),
            last_tested_target_revision: None,
            last_batch_test_revision: std::collections::BTreeMap::new(),
            land_merge_pending: Vec::new(),
            tree_conflict_notified: HashSet::new(),
            next_batch_id: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StepResult {
    pub snapshot: EngineSnapshot,
    pub commands: Vec<EngineCommand>,
}

/// Pure merge-queue state machine.
#[derive(Clone, Debug)]
pub struct Engine {
    inner: EngineSnapshot,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            inner: EngineSnapshot {
                config,
                ..Default::default()
            },
        }
    }

    pub fn from_snapshot(snapshot: EngineSnapshot) -> Self {
        Self { inner: snapshot }
    }

    pub fn snapshot(&self) -> &EngineSnapshot {
        &self.inner
    }

    /// Preserve already observed isolated failures while the runner reads their confirmation.
    pub fn retain_isolated_failure_confirmation(&mut self, batch: BatchId) {
        if self.inner.batches.iter().any(|row| {
            row.id == batch
                && row.pull_requests.len() == 1
                && row.speculative_base.is_empty()
                && matches!(row.status, BatchStatus::Testing { .. })
        }) {
            self.inner.confirming_isolated_failures.insert(batch);
        }
    }

    pub fn step(&mut self, event: EngineEvent) -> Result<StepResult, EngineError> {
        let mut commands = Vec::new();
        let mut run_maybe_start_batch = true;

        // Persisted parallel batches may have included a PR whose target hold is still active.
        let stale: Vec<_> = self
            .inner
            .batches
            .iter()
            .filter_map(|batch| {
                (!batch.land_dispatched
                    && matches!(
                        batch.status,
                        BatchStatus::Forming
                            | BatchStatus::Testing { .. }
                            | BatchStatus::Passed { .. }
                    )
                    && batch
                        .speculative_base
                        .iter()
                        .any(|pr| self.inner.held_until_target_moves.contains(pr)))
                .then_some(batch.id)
            })
            .collect();
        for batch in stale {
            self.abort_batch_stale(
                batch,
                "speculative base includes a PR held for target validation",
            )?;
        }

        match event {
            EngineEvent::HostDependencyCycles {
                cycles,
                updated_dependencies,
            } => {
                let changed: BTreeSet<_> = updated_dependencies.iter().map(|(pr, _)| *pr).collect();
                for (pr, dependencies) in updated_dependencies {
                    if let Some(item) = self.inner.queue.iter_mut().find(|item| item.pr == pr) {
                        item.depends_on = dependencies;
                    }
                }
                let mut stale = Vec::new();
                for row in &self.inner.batches {
                    if !changed.iter().any(|pr| Self::batch_references_pr(row, *pr)) {
                        continue;
                    }
                    match row.status {
                        BatchStatus::Testing { .. } => {
                            self.inner.dependency_edited_batches.insert(row.id);
                        }
                        BatchStatus::Forming | BatchStatus::Passed { .. }
                            if !self.batch_dependencies_satisfied(row.id) =>
                        {
                            stale.push(row.id)
                        }
                        _ => {}
                    }
                }
                for batch in stale {
                    self.abort_batch_stale(
                        batch,
                        "updated dependencies were absent from the batch",
                    )?;
                }
                self.update_dependency_cycles(cycles, &mut commands);
                self.refresh_dependency_status();
            }
            EngineEvent::Enqueue {
                pr,
                priority,
                integration_deferred,
                prerequisites_met,
                depends_on,
                lane,
                arm_generation,
                max_batch_size_override,
            } => {
                self.enqueue(
                    pr,
                    priority,
                    integration_deferred,
                    prerequisites_met,
                    depends_on,
                    lane,
                    arm_generation,
                    max_batch_size_override,
                )?;
                if self.inner.config.hotfix_preempts_testing
                    && priority >= self.inner.config.hotfix_priority_threshold
                {
                    self.preempt_testing_for_hotfix(priority);
                }
            }
            EngineEvent::PrerequisitesMet { pr } => self.prerequisites_met(pr)?,
            EngineEvent::ResumeQueue => {
                self.inner.queue_halted = false;
                self.inner.consecutive_batch_failures = 0;
            }
            EngineEvent::SetLandFreeze {
                frozen,
                merge_priority_gte,
                land_without_retest,
            } => {
                self.set_land_freeze(
                    frozen,
                    merge_priority_gte,
                    land_without_retest,
                    &mut commands,
                );
            }
            EngineEvent::SetCiAvailable { available } => self.inner.ci_available = available,
            EngineEvent::FlushBatchFormation => {
                self.flush_batch_formation(&mut commands)?;
            }
            EngineEvent::FormationDeadlineElapsed { force_partial } => {
                self.formation_deadline_elapsed(force_partial, &mut commands)?;
            }
            EngineEvent::BatchRevisionEmpty {
                batch,
                drop_pr,
                reason,
            } => self.batch_revision_empty(batch, drop_pr, &reason, &mut commands)?,
            EngineEvent::ReorderQueue { pr, before } => self.reorder_queue(pr, before)?,
            EngineEvent::BatchCiTimedOut { batch, reason } => {
                self.batch_failed(
                    batch,
                    reason,
                    CiFailureKind::Transient,
                    None,
                    None,
                    &mut commands,
                )?;
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::BatchTreeConflict {
                batch,
                drop_pr,
                reason: _,
            } => self.batch_tree_conflict(batch, drop_pr, &mut commands)?,
            EngineEvent::BatchFlakeRetry { batch } => {
                self.batch_flake_retry(batch, &mut commands)?;
            }
            EngineEvent::Dequeue { pr, reason } => {
                if !self.dequeue_from_testing_batch(pr) {
                    self.detach_from_forming_batch(pr);
                }
                for (evicted_pr, eviction_reason) in self.evict(pr, reason.clone())? {
                    commands.push(EngineCommand::NotifyEvicted {
                        pr: evicted_pr,
                        reason: eviction_reason,
                    });
                }
            }
            EngineEvent::HeldPullRequestUpdated { pr } => {
                if self
                    .inner
                    .dependency_cycles
                    .iter()
                    .any(|cycle| cycle.contains(&pr))
                {
                    return Ok(StepResult {
                        snapshot: self.inner.clone(),
                        commands,
                    });
                }
                self.inner.flake_held.remove(&pr);
                self.inner.interaction_held.remove(&pr);
                self.inner.order_held.remove(&pr);
                self.inner.target_validation_held.remove(&pr);
                if self.inner.held_until_target_moves.remove(&pr) {
                    if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                        if item.status == QueueItemStatus::BisectHeld {
                            item.status = QueueItemStatus::WaitingForDependencies;
                        }
                    }
                    self.refresh_dependency_status();
                    // Let already-tested work land before forming a batch for the new head.
                    run_maybe_start_batch = false;
                }
            }
            EngineEvent::BatchRevisionReady { batch, revision } => {
                if self
                    .inner
                    .batches
                    .iter()
                    .any(|b| b.id == batch && matches!(b.status, BatchStatus::Forming))
                {
                    if self.batch_merge_stack_has_evicted(batch) {
                        self.abort_batch_stale(
                            batch,
                            "revision ready but merge stack contains evicted pull request",
                        )?;
                    } else {
                        self.set_batch_testing(batch, revision.clone())?;
                        commands.push(EngineCommand::RunCi { batch, revision });
                    }
                }
            }
            EngineEvent::BatchCiPassed { batch } => {
                self.batch_passed(batch, &mut commands)?;
            }
            EngineEvent::BatchCiFailed {
                batch,
                reason,
                kind,
                culprit_belief,
                failure_evidence,
            } => {
                self.batch_failed(
                    batch,
                    reason,
                    kind,
                    culprit_belief,
                    failure_evidence.as_ref(),
                    &mut commands,
                )?;
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::TipValidationComplete {
                batch,
                batch_failed,
                tip_failed,
            } => {
                self.tip_validation_complete(batch, batch_failed, tip_failed, &mut commands)?;
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::TargetRecheckDue => {
                if self.inner.target_branch_red {
                    self.inner.queue_halted = true;
                }
            }
            EngineEvent::TargetHealthChecked { revision, passed } => {
                if revision == self.inner.target_head_revision {
                    if passed {
                        let target_was_red = self.inner.target_branch_red;
                        self.inner.target_red_by_run = None;
                        self.release_held_for_red_target();
                        if target_was_red {
                            self.clear_target_red();
                        }
                    } else {
                        let reason = "target-only CI did not pass";
                        self.invalidate_testing_batches_for_reason(reason, false);
                        if let Some(batch) = self.forming_batch_id() {
                            self.abort_batch_stale(batch, reason)?;
                        }
                        self.mark_target_red();
                        self.inner.target_red_by_run = Some(revision);
                    }
                }
            }
            EngineEvent::TipValidationUnknown { batch, .. } => {
                self.tip_validation_unknown(batch);
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::TipValidationStale { batch } => {
                const MAX_TARGET_RESTARTS: u8 = 2;
                if let [pr] = self.batch_pull_requests(batch).as_slice() {
                    if self.inner.awaiting_target_run.contains(pr) && !self.pr_is_terminal(*pr) {
                        let attempts = self
                            .inner
                            .target_validation_restarts
                            .entry(batch)
                            .or_default();
                        if *attempts < MAX_TARGET_RESTARTS {
                            *attempts += 1;
                            commands.push(EngineCommand::RunTipChecks {
                                batch,
                                base_revision: self.inner.target_head_revision.clone(),
                            });
                        } else {
                            self.hold_exhausted_target_validation(
                                batch,
                                "Held because the target kept moving during isolated CI validation. Push a new commit to retry.",
                                &mut commands,
                            );
                            run_maybe_start_batch = self.bisect_idle_for_formation();
                        }
                    }
                }
            }
            EngineEvent::TipValidationExhausted { batch, reason } => {
                self.hold_exhausted_target_validation(batch, &reason, &mut commands);
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::OrderValidationHeld { batch } => {
                let prs = self.batch_pull_requests(batch);
                if let [pr] = prs.as_slice() {
                    if self.inner.awaiting_target_run.contains(pr) && !self.pr_is_terminal(*pr) {
                        self.tip_validation_unknown(batch);
                        self.inner.order_held.insert(*pr);
                    }
                }
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::RetryAfterOrderHold { pr } => {
                if !self.inner.target_branch_red && self.inner.order_held.remove(&pr) {
                    self.inner.held_until_target_moves.remove(&pr);
                    if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                        if item.status == QueueItemStatus::BisectHeld {
                            item.status = QueueItemStatus::WaitingForDependencies;
                        }
                    }
                    self.refresh_dependency_status();
                }
            }
            EngineEvent::BatchFlakeHeld { batch, reason } => {
                if self.inner.batches.iter().any(|row| {
                    row.id == batch
                        && row.pull_requests.len() == 1
                        && row.speculative_base.is_empty()
                        && (matches!(row.status, BatchStatus::Testing { .. })
                            || self
                                .inner
                                .awaiting_target_run
                                .contains(&row.pull_requests[0]))
                }) {
                    let pr = self.batch_pull_requests(batch)[0];
                    self.invalidate_batches_referencing_pr(pr);
                    self.abort_batch_stale(batch, &reason)?;
                    self.inner.ci_attempts.remove(&batch);
                    self.tip_validation_unknown(batch);
                    self.inner.flake_held.insert(pr);
                }
                run_maybe_start_batch = self.bisect_idle_for_formation();
            }
            EngineEvent::MergeSucceeded { pr } => {
                self.mark_merged(pr)?;
                self.invalidate_testing_batches_after_land(pr);
            }
            EngineEvent::MergeFailed { pr, reason } => {
                if self.merge_failed_recoverable(&reason) {
                    self.recover_merge_failure(pr, &reason)?;
                } else {
                    self.evict(pr, reason)?;
                }
            }
            EngineEvent::TargetBranchAdvanced { revision, force } => {
                if self.inner.target_red_by_run.as_ref() != Some(&revision) {
                    self.inner.target_red_by_run = None;
                }
                if self.inner.target_red_revision.as_ref() != Some(&revision) {
                    self.release_held_for_red_target();
                }
                self.inner.target_head_revision = revision;
                if force {
                    self.evict_all_on_force_push(&mut commands)?;
                } else {
                    self.invalidate_testing_batches();
                    self.invalidate_stale_passed_batches();
                }
            }
            EngineEvent::TargetBranchHealth { red } => {
                if red {
                    self.mark_target_red();
                } else if !self.target_known_red_by_run() {
                    self.clear_target_red();
                }
            }
        }

        self.continue_interaction_investigation(&mut commands);
        if run_maybe_start_batch {
            self.maybe_start_batch(&mut commands);
        }
        self.drain_ready_to_merge_probes(&mut commands);
        self.kick_foreign_bisect_if_idle(&mut commands);
        self.resume_primary_bisect_when_foreign_idle(&mut commands);
        self.dispatch_lands(&mut commands);
        self.refresh_land_merge_pending();

        Ok(StepResult {
            snapshot: self.inner.clone(),
            commands,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue(
        &mut self,
        pr: PullRequestId,
        priority: u32,
        integration_deferred: bool,
        prerequisites_met: bool,
        depends_on: Vec<PullRequestId>,
        lane: String,
        arm_generation: u32,
        max_batch_size_override: Option<usize>,
    ) -> Result<(), EngineError> {
        if let Some(existing) = self.inner.queue.iter().find(|q| q.pr == pr) {
            if let QueueItemStatus::Evicted { .. } = existing.status {
                if self.inner.config.block_reenqueue_without_new_arm
                    && arm_generation <= existing.arm_generation
                {
                    return Err(EngineError::ReenqueueBlocked(pr));
                }
                self.inner.queue.retain(|q| q.pr != pr);
            } else {
                return Ok(());
            }
        }
        if would_create_cycle(&self.inner.queue, pr, &depends_on) {
            return Err(EngineError::InvalidTransition(
                "depends_on would create a cycle".into(),
            ));
        }
        self.inner.tree_conflict_notified.remove(&pr);
        let status = if !prerequisites_met {
            QueueItemStatus::WaitingForPrerequisites
        } else {
            QueueItemStatus::WaitingForDependencies
        };
        let item = QueueItem {
            pr,
            status,
            priority,
            integration_deferred,
            depends_on,
            lane,
            max_batch_size_override,
            arm_generation,
        };
        let insert_at = self
            .inner
            .queue
            .iter()
            .position(|q| q.priority < priority)
            .unwrap_or(self.inner.queue.len());
        self.inner.queue.insert(insert_at, item);
        self.refresh_dependency_status();
        Ok(())
    }

    fn reorder_queue(
        &mut self,
        pr: PullRequestId,
        before: PullRequestId,
    ) -> Result<(), EngineError> {
        self.detach_from_forming_batch(pr);
        let item = self
            .inner
            .queue
            .iter()
            .find(|q| q.pr == pr)
            .cloned()
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        if !matches!(
            item.status,
            QueueItemStatus::Pending
                | QueueItemStatus::WaitingForDependencies
                | QueueItemStatus::InBatch { .. }
        ) {
            return Err(EngineError::InvalidTransition(
                "reorder only allowed for queued pull requests".into(),
            ));
        }
        let before_idx = self
            .inner
            .queue
            .iter()
            .position(|q| q.pr == before)
            .ok_or(EngineError::UnknownPullRequest(before))?;
        let mut item = item;
        if matches!(item.status, QueueItemStatus::InBatch { .. }) {
            item.status = QueueItemStatus::Pending;
        }
        self.inner.queue.retain(|q| q.pr != pr);
        let insert_at = self
            .inner
            .queue
            .iter()
            .position(|q| q.pr == before)
            .unwrap_or(before_idx);
        self.inner.queue.insert(insert_at, item);
        Ok(())
    }

    fn formation_deadline_elapsed(
        &mut self,
        force_partial: bool,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        self.fill_forming_batch();
        let Some(batch_id) = self.forming_batch_id() else {
            return Ok(());
        };
        let pull_requests = self.batch_pull_requests(batch_id);
        if pull_requests.is_empty() {
            return Ok(());
        }
        if !force_partial && pull_requests.len() < self.inner.config.min_batch_size {
            return Ok(());
        }
        self.emit_start_batch(batch_id, pull_requests, commands);
        Ok(())
    }

    fn batch_revision_empty(
        &mut self,
        batch: BatchId,
        drop_pr: PullRequestId,
        reason: &str,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        if self.active_interaction_probe() == Some(batch) {
            let candidates = self
                .inner
                .bisect
                .session
                .as_ref()
                .map(|s| s.original_prs.clone())
                .unwrap_or_default();
            self.abort_batch_stale(batch, "pair tree could not be built")?;
            self.hold_interaction(&candidates, "pair tree could not be built", commands);
            return Ok(());
        }
        let remaining = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            if !matches!(b.status, BatchStatus::Forming) {
                return Err(EngineError::BatchNotForming(batch));
            }
            b.pull_requests.retain(|p| *p != drop_pr);
            b.pull_requests.clone()
        };
        for (evicted_pr, eviction_reason) in self.evict(drop_pr, reason.to_owned())? {
            commands.push(EngineCommand::NotifyEvicted {
                pr: evicted_pr,
                reason: eviction_reason,
            });
        }
        if remaining.is_empty() {
            self.inner.batches.retain(|b| b.id != batch);
        } else {
            if let Some(b) = self.inner.batches.iter_mut().find(|b| b.id == batch) {
                b.start_dispatched = false;
                b.formation_closed = false;
            }
            self.emit_start_batch(batch, remaining, commands);
        }
        Ok(())
    }

    fn set_land_freeze(
        &mut self,
        frozen: bool,
        merge_priority_gte: Option<u32>,
        land_without_retest: bool,
        commands: &mut Vec<EngineCommand>,
    ) {
        self.inner.land_frozen = frozen;
        self.inner.land_freeze_merge_priority_gte = if frozen { merge_priority_gte } else { None };
        if !frozen
            && land_without_retest
            && self.inner.last_tested_target_revision.as_ref()
                == Some(&self.inner.target_head_revision)
        {
            self.dispatch_lands(commands);
        }
    }

    /// Emit at most one land command per batch; only the earliest passed batch in queue order.
    fn dispatch_lands(&mut self, commands: &mut Vec<EngineCommand>) {
        self.close_terminal_passed_batches();
        // Advancing the target here would invalidate an isolated PR's pending proof.
        // Passing siblings can keep their results until validation completes or expires.
        if self.target_known_red_by_run() || !self.inner.awaiting_target_run.is_empty() {
            return;
        }
        let mut candidates: Vec<(usize, BatchId, Revision, Vec<PullRequestId>)> = self
            .inner
            .batches
            .iter()
            .filter(|b| !b.is_bisect_probe && !b.land_dispatched)
            .filter_map(|b| {
                let BatchStatus::Passed { revision } = &b.status else {
                    return None;
                };
                if self.passed_batch_members_terminal(&b.pull_requests) {
                    return None;
                }
                let key = Self::batch_land_order_key(b, &self.inner.queue);
                Some((key, b.id, revision.clone(), b.pull_requests.clone()))
            })
            .collect();
        candidates.sort_by_key(|(key, _, _, _)| *key);
        let Some((_, batch_id, revision, pull_requests)) = candidates.into_iter().next() else {
            return;
        };
        if !self.batch_merge_stack_is_clean(batch_id) {
            return;
        }
        if !self.batch_may_land(batch_id, pull_requests.as_slice()) {
            return;
        }
        if self.inner.land_frozen {
            let threshold = self.inner.land_freeze_merge_priority_gte;
            let allowed = pull_requests.iter().all(|pr| {
                self.inner
                    .queue
                    .iter()
                    .find(|q| q.pr == *pr)
                    .is_some_and(|q| {
                        threshold.is_some_and(|min| q.priority >= min)
                            && matches!(
                                q.status,
                                QueueItemStatus::ReadyToLand { batch } if batch == batch_id
                            )
                    })
            });
            if !allowed {
                return;
            }
        }
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.land_dispatched = true;
        }
        commands.push(EngineCommand::LandTestedRevision {
            batch: batch_id,
            revision,
            pull_requests,
        });
        self.refresh_land_merge_pending();
    }

    fn passed_batch_members_terminal(&self, pull_requests: &[PullRequestId]) -> bool {
        pull_requests.iter().all(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| {
                    matches!(
                        q.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    )
                })
        })
    }

    fn close_terminal_passed_batches(&mut self) {
        let done: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Passed { .. }))
            .filter(|b| self.passed_batch_members_terminal(&b.pull_requests))
            .map(|b| b.id)
            .collect();
        for batch in &mut self.inner.batches {
            if done.contains(&batch.id) {
                batch.land_dispatched = true;
            }
        }
    }

    fn refresh_land_merge_pending(&mut self) {
        self.inner.land_merge_pending = self
            .inner
            .batches
            .iter()
            .filter(|b| b.land_dispatched)
            .flat_map(|b| b.pull_requests.iter())
            .copied()
            .filter(|pr| {
                self.inner
                    .queue
                    .iter()
                    .find(|q| q.pr == *pr)
                    .is_some_and(|q| {
                        !matches!(
                            q.status,
                            QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                        )
                    })
            })
            .collect();
    }

    /// Pending PR with no active/passed batch may sit at the front while parallel batches finished (extended fuzz).
    fn inert_pending_not_blocking_land(
        item: &QueueItem,
        queue: &[QueueItem],
        batches: &[Batch],
        land_min_index: usize,
    ) -> bool {
        if !matches!(item.status, QueueItemStatus::Pending) {
            return false;
        }
        let Some(item_idx) = queue.iter().position(|q| q.pr == item.pr) else {
            return false;
        };
        if item_idx >= land_min_index {
            return false;
        }
        !batches.iter().any(|b| {
            b.pull_requests.contains(&item.pr)
                && matches!(
                    b.status,
                    BatchStatus::Forming | BatchStatus::Testing { .. } | BatchStatus::Passed { .. }
                )
        })
    }

    /// Dependency waiter enqueued ahead of its dependency must not block unrelated lands.
    fn dependency_waiter_not_blocking_land(
        item: &QueueItem,
        queue: &[QueueItem],
        land_min_index: usize,
    ) -> bool {
        if !matches!(
            item.status,
            QueueItemStatus::WaitingForDependencies | QueueItemStatus::WaitingForPrerequisites
        ) {
            return false;
        }
        if item.depends_on.is_empty() {
            return false;
        }
        if evicted_dependency(item, queue).is_some() {
            return true;
        }
        item.depends_on.iter().all(|dep| {
            let Some(dep_idx) = queue.iter().position(|q| q.pr == *dep) else {
                return true;
            };
            match queue[dep_idx].status {
                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. } => true,
                _ => dep_idx >= land_min_index,
            }
        })
    }

    /// True when every earlier queue position is terminal and this batch is the earliest passed waiter.
    fn batch_may_land(&self, batch_id: BatchId, pull_requests: &[PullRequestId]) -> bool {
        let Some(min_index) = pull_requests
            .iter()
            .filter_map(|pr| self.inner.queue.iter().position(|q| q.pr == *pr))
            .min()
        else {
            return false;
        };
        for (idx, item) in self.inner.queue.iter().enumerate() {
            if idx >= min_index {
                break;
            }
            if !self.inner.target_branch_red
                && item.status == QueueItemStatus::BisectHeld
                && self.inner.held_until_target_moves.contains(&item.pr)
            {
                continue;
            }
            if Self::dependency_waiter_not_blocking_land(item, &self.inner.queue, min_index) {
                continue;
            }
            if Self::inert_pending_not_blocking_land(
                item,
                &self.inner.queue,
                &self.inner.batches,
                min_index,
            ) {
                continue;
            }
            if !matches!(
                item.status,
                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
            ) {
                return false;
            }
        }
        let our_key = min_index;
        for batch in &self.inner.batches {
            if batch.is_bisect_probe || batch.id == batch_id || batch.land_dispatched {
                continue;
            }
            let BatchStatus::Passed { .. } = batch.status else {
                continue;
            };
            if self.passed_batch_members_terminal(&batch.pull_requests) {
                continue;
            }
            let key = Self::batch_land_order_key(batch, &self.inner.queue);
            if key < our_key {
                return false;
            }
        }
        pull_requests.iter().all(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| {
                    matches!(
                        q.status,
                        QueueItemStatus::ReadyToLand { batch } if batch == batch_id
                    )
                })
        })
    }

    fn preempt_testing_for_hotfix(&mut self, incoming_priority: u32) {
        let testing_ids: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }) && !b.is_bisect_probe)
            .filter(|b| {
                b.pull_requests
                    .iter()
                    .filter_map(|pr| self.inner.queue.iter().find(|q| q.pr == *pr))
                    .map(|q| q.priority)
                    .max()
                    .is_some_and(|p| p < incoming_priority)
            })
            .map(|b| b.id)
            .collect();
        for batch_id in testing_ids {
            let prs = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: "preempted by higher-priority hotfix".into(),
                };
            }
            for p in prs {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    fn evict_all_on_force_push(
        &mut self,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        self.invalidate_testing_batches();
        let victims: Vec<_> = self
            .inner
            .queue
            .iter()
            .filter(|q| {
                !matches!(
                    q.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            })
            .map(|q| q.pr)
            .collect();
        for pr in victims {
            for (evicted_pr, reason) in self.evict(pr, "target branch force-pushed".into())? {
                commands.push(EngineCommand::NotifyEvicted {
                    pr: evicted_pr,
                    reason,
                });
            }
        }
        Ok(())
    }

    fn refresh_dependency_status(&mut self) {
        let queue = self.inner.queue.clone();
        for item in &mut self.inner.queue {
            if item.status == QueueItemStatus::WaitingForPrerequisites {
                continue;
            }
            if matches!(
                item.status,
                QueueItemStatus::Merged
                    | QueueItemStatus::Evicted { .. }
                    | QueueItemStatus::InBatch { .. }
                    | QueueItemStatus::ReadyToLand { .. }
                    | QueueItemStatus::ReadyToMerge
                    | QueueItemStatus::BisectHeld
                    | QueueItemStatus::PendingFailure { .. }
            ) {
                continue;
            }
            if dependencies_ready_for_pending(item, &queue) {
                item.status = QueueItemStatus::Pending;
            } else if item.status == QueueItemStatus::Pending {
                item.status = QueueItemStatus::WaitingForDependencies;
            }
        }
    }

    fn prerequisites_met(&mut self, pr: PullRequestId) -> Result<(), EngineError> {
        let item = self
            .inner
            .queue
            .iter_mut()
            .find(|q| q.pr == pr)
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        if item.status == QueueItemStatus::WaitingForPrerequisites {
            item.status = QueueItemStatus::WaitingForDependencies;
        }
        self.refresh_dependency_status();
        Ok(())
    }

    fn record_batch_failure_outcome(&mut self, evicted: bool) {
        if !evicted {
            return;
        }
        self.inner.consecutive_batch_failures += 1;
        if self.inner.config.max_consecutive_batch_failures > 0
            && self.inner.consecutive_batch_failures
                >= self.inner.config.max_consecutive_batch_failures
        {
            self.inner.queue_halted = true;
        }
    }

    fn record_batch_success(&mut self) {
        self.inner.consecutive_batch_failures = 0;
    }

    /// Dequeue during CI: cancel the testing batch; other PRs return to `Pending`.
    fn dequeue_from_testing_batch(&mut self, pr: PullRequestId) -> bool {
        let batch_id = self.inner.batches.iter().find_map(|b| {
            if matches!(b.status, BatchStatus::Testing { .. }) && b.pull_requests.contains(&pr) {
                Some(b.id)
            } else {
                None
            }
        });
        let Some(batch_id) = batch_id else {
            return false;
        };

        let prs = self.batch_pull_requests(batch_id);
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.status = BatchStatus::Failed {
                reason: "pull request dequeued during batch ci".into(),
            };
        }
        for p in prs {
            if p == pr {
                continue;
            }
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                item.status = QueueItemStatus::Pending;
            }
        }
        true
    }

    /// Stale speculative CI when `develop` moves (A7).
    fn invalidate_testing_batches(&mut self) {
        self.invalidate_testing_batches_for_reason("target branch advanced", true);
    }

    fn batch_tested_base_is_stale(&self, batch: &Batch) -> bool {
        batch
            .tested_base_revision
            .as_ref()
            .is_some_and(|base| base != &self.inner.target_head_revision)
    }

    /// Passed batches tested on an old target tip must re-test before land (audit #28).
    fn invalidate_stale_passed_batches(&mut self) {
        let stale: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| {
                !b.is_bisect_probe
                    && matches!(b.status, BatchStatus::Passed { .. })
                    && self.batch_tested_base_is_stale(b)
            })
            .map(|b| b.id)
            .collect();
        for batch_id in stale {
            self.invalidate_passed_batch_for_stale_base(batch_id);
        }
    }

    fn invalidate_passed_batch_for_stale_base(&mut self, batch_id: BatchId) {
        let prs = self.batch_pull_requests(batch_id);
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.status = BatchStatus::Failed {
                reason: "target branch advanced since batch passed".into(),
            };
            batch.land_dispatched = false;
        }
        for p in prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                match item.status {
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. } => {}
                    _ => item.status = QueueItemStatus::Pending,
                }
            }
        }
    }

    fn merge_failed_recoverable(&self, reason: &str) -> bool {
        let r = reason.to_lowercase();
        r.contains("head moved since batch test")
            || r.contains("502")
            || r.contains("503")
            || r.contains("504")
            || r.contains("429")
            || r.contains("timeout")
    }

    fn recover_merge_failure(
        &mut self,
        pr: PullRequestId,
        reason: &str,
    ) -> Result<(), EngineError> {
        let head_moved = reason
            .to_lowercase()
            .contains("head moved since batch test");
        let landing_batches: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| b.land_dispatched && b.pull_requests.contains(&pr))
            .map(|b| b.id)
            .collect();
        for batch_id in landing_batches {
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.land_dispatched = false;
            }
            if head_moved {
                if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                    if matches!(batch.status, BatchStatus::Passed { .. }) {
                        batch.status = BatchStatus::Failed {
                            reason: "PR head moved after batch test".into(),
                        };
                    }
                }
            }
            let passed = self
                .inner
                .batches
                .iter()
                .find(|b| b.id == batch_id)
                .is_some_and(|b| matches!(b.status, BatchStatus::Passed { .. }));
            for member in self.batch_pull_requests(batch_id) {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == member) {
                    if matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        continue;
                    }
                    if head_moved && member == pr {
                        item.status = QueueItemStatus::Pending;
                    } else if passed {
                        item.status = QueueItemStatus::ReadyToLand { batch: batch_id };
                    }
                }
            }
        }
        self.refresh_land_merge_pending();
        Ok(())
    }

    fn invalidate_testing_batches_for_reason(&mut self, reason: &str, preserve_confirmation: bool) {
        let testing_ids: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| {
                matches!(b.status, BatchStatus::Testing { .. })
                    && !(preserve_confirmation
                        && self.inner.confirming_isolated_failures.contains(&b.id))
            })
            .map(|b| b.id)
            .collect();

        for batch_id in testing_ids {
            self.inner.confirming_isolated_failures.remove(&batch_id);
            let prs = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: reason.to_owned(),
                };
            }
            for p in prs {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    match item.status {
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. } => {}
                        _ => item.status = QueueItemStatus::Pending,
                    }
                }
            }
        }
    }

    /// Remove a PR from an open forming batch (e.g. manual dequeue before `StartBatch`).
    fn detach_from_forming_batch(&mut self, pr: PullRequestId) {
        for batch in &mut self.inner.batches {
            if batch.status == BatchStatus::Forming {
                batch.pull_requests.retain(|p| *p != pr);
            }
        }
        self.inner
            .batches
            .retain(|b| !(b.status == BatchStatus::Forming && b.pull_requests.is_empty()));
    }

    fn evict(
        &mut self,
        pr: PullRequestId,
        reason: String,
    ) -> Result<Vec<(PullRequestId, String)>, EngineError> {
        self.evict_with_dependency_policy(pr, reason, true)
    }

    fn evict_confirmed_breaker(
        &mut self,
        pr: PullRequestId,
        reason: String,
    ) -> Result<Vec<(PullRequestId, String)>, EngineError> {
        self.evict_with_dependency_policy(pr, reason, false)
    }

    fn evict_with_dependency_policy(
        &mut self,
        pr: PullRequestId,
        reason: String,
        evict_dependents: bool,
    ) -> Result<Vec<(PullRequestId, String)>, EngineError> {
        if self.inner.queue.iter().all(|q| q.pr != pr) {
            return Err(EngineError::UnknownPullRequest(pr));
        }

        let mut evictions = Vec::new();
        let mut pending: Vec<(PullRequestId, String)> = vec![(pr, reason)];
        while let Some((target, target_reason)) = pending.pop() {
            self.inner.held_until_target_moves.remove(&target);
            self.inner.flake_held.remove(&target);
            self.inner.interaction_held.remove(&target);
            self.inner.order_held.remove(&target);
            self.inner.target_validation_held.remove(&target);
            let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == target) else {
                continue;
            };
            if matches!(
                item.status,
                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
            ) {
                continue;
            }
            item.status = QueueItemStatus::Evicted {
                reason: target_reason.clone(),
            };
            evictions.push((target, target_reason));
            self.invalidate_batches_referencing_pr(target);
            self.inner.awaiting_target_run.remove(&target);
            self.drop_from_bisect(target);

            let dependents = transitive_dependents(&self.inner.queue, target);
            for dependent in dependents {
                if self.pr_is_terminal(dependent) {
                    continue;
                }
                if evict_dependents {
                    pending.push((
                        dependent,
                        format!("depends on evicted pull request {}", target.0),
                    ));
                    continue;
                }
                self.invalidate_batches_referencing_pr(dependent);
                self.inner.awaiting_target_run.remove(&dependent);
                self.drop_from_bisect(dependent);
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == dependent) {
                    if item.status != QueueItemStatus::WaitingForPrerequisites {
                        item.status = QueueItemStatus::WaitingForDependencies;
                    }
                }
            }
        }
        Ok(evictions)
    }

    fn set_batch_testing(
        &mut self,
        batch: BatchId,
        revision: crate::ids::Revision,
    ) -> Result<(), EngineError> {
        let b = self
            .inner
            .batches
            .iter_mut()
            .find(|b| b.id == batch)
            .ok_or(EngineError::UnknownBatch(batch))?;
        b.status = BatchStatus::Testing { revision };
        Ok(())
    }

    fn batch_passed(
        &mut self,
        batch: BatchId,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        if !self
            .inner
            .batches
            .iter()
            .any(|b| b.id == batch && matches!(b.status, BatchStatus::Testing { .. }))
        {
            return Ok(());
        }
        if self.inner.dependency_edited_batches.remove(&batch)
            && !self.batch_dependencies_satisfied(batch)
        {
            self.abort_batch_stale(
                batch,
                "updated dependencies were absent from the tested tree",
            )?;
            self.refresh_dependency_status();
            return Ok(());
        }
        if self.inner.confirming_isolated_failures.remove(&batch)
            && self
                .inner
                .batches
                .iter()
                .any(|row| row.id == batch && self.batch_tested_base_is_stale(row))
        {
            self.abort_batch_stale(batch, "isolated pass was on a previous target")?;
            return Ok(());
        }
        if self.active_interaction_probe() == Some(batch) {
            self.finish_passing_interaction_probe(batch)?;
            return Ok(());
        }
        if self.batch_merge_stack_has_evicted(batch) {
            self.abort_batch_stale(
                batch,
                "ci passed but merge stack contains evicted pull request",
            )?;
            return Ok(());
        }
        let (prs, is_probe, batch_id) = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            let prs = b.pull_requests.clone();
            let was_testing = matches!(b.status, BatchStatus::Testing { .. });
            let tested_revision = match &b.status {
                BatchStatus::Testing { revision } => revision.clone(),
                _ => crate::ids::Revision(String::new()),
            };
            let is_probe = b.is_bisect_probe;
            if b.tested_base_revision.is_none() {
                b.tested_base_revision = Some(self.inner.target_head_revision.clone());
            }
            b.status = BatchStatus::Passed {
                revision: tested_revision,
            };
            if was_testing && !is_probe {
                self.inner.last_tested_target_revision =
                    Some(self.inner.target_head_revision.clone());
            }
            (prs, is_probe, batch)
        };
        self.inner.ci_attempts.remove(&batch);
        self.inner.bisect.record_pass(&prs);
        self.clear_pending_failure_clearance(&prs);
        if !is_probe {
            for pr in &prs {
                self.invalidate_batches_sharing_member_except(*pr, Some(batch_id), &prs);
            }
        }
        for pr in &prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                if matches!(
                    item.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                ) {
                    continue;
                }
                item.status = if is_probe {
                    QueueItemStatus::ReadyToMerge
                } else {
                    QueueItemStatus::ReadyToLand { batch: batch_id }
                };
            }
        }
        self.record_batch_success();
        self.on_successor_batch_finished(&prs, commands)?;
        let is_probe = self
            .inner
            .batches
            .iter()
            .find(|b| b.id == batch)
            .is_some_and(|b| b.is_bisect_probe);
        let mut replanned_bisect = false;
        if is_probe
            && self.inner.bisect.session.is_some()
            && self.bisect_probe_in_active_session(&prs)
        {
            let use_score_replan = {
                let budget = self.inner.config.attribution.max_ranked_probes;
                let live: Vec<u64> = self
                    .inner
                    .bisect
                    .session
                    .as_ref()
                    .map(|s| s.belief.order.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|id| !self.pr_is_terminal(PullRequestId(*id)))
                    .collect();
                let session = self.inner.bisect.session.as_mut().unwrap();
                let probe_ids: Vec<u64> = prs.iter().map(|p| p.0).collect();
                // PRs evicted or merged while this probe ran are no longer suspects.
                session.belief = observe_probe_pass(&session.belief.retain_ids(&live), &probe_ids);
                session.ranked_probes += 1;
                if session.ranked_probes >= budget && !session.belief.is_uniform() {
                    session.belief = coalesce_attribution::halving_fallback(&session.belief);
                }
                session.score_driven
            };
            if use_score_replan {
                let (action, plan_reason, plan_kind, belief) = {
                    self.clear_bisect_segments();
                    let session = self.inner.bisect.session.as_mut().unwrap();
                    let plan_reason = session.reason.clone();
                    let plan_kind = session.kind;
                    let action = replan_after_probe_pass(
                        &session.belief,
                        &plan_reason,
                        &self.inner.config.attribution,
                    );
                    let belief = session.belief.clone();
                    (action, plan_reason, plan_kind, belief)
                };
                self.apply_batch_failure_action(
                    Some(batch),
                    action,
                    &prs,
                    plan_reason,
                    plan_kind,
                    belief,
                    commands,
                )?;
                replanned_bisect = true;
            }
        }
        if !replanned_bisect || !self.inner.bisect_segments.is_empty() {
            self.continue_bisect_queue(commands);
        }
        if is_probe && !self.bisect_probe_in_active_session(&prs) {
            self.continue_foreign_bisect_queue(commands);
        }
        self.resume_primary_bisect_when_foreign_idle(commands);
        self.maybe_launch_nway_full_retest(commands);
        if self
            .inner
            .bisect
            .session
            .as_ref()
            .is_some_and(|s| s.full_retest_launched)
        {
            let originals = self
                .inner
                .bisect
                .session
                .as_ref()
                .map(|s| s.original_prs.clone())
                .unwrap_or_default();
            if originals.len() == prs.len() && originals.iter().all(|pr| prs.contains(pr)) {
                self.inner.bisect.clear_session();
            }
        }
        Ok(())
    }

    /// Successor evidence cleared pending-failure holds (`catalog #45`).
    fn clear_pending_failure_clearance(&mut self, batch_prs: &[PullRequestId]) {
        let batch_set: HashSet<PullRequestId> = batch_prs.iter().copied().collect();
        let mut to_clear = Vec::new();
        for item in &self.inner.queue {
            if let QueueItemStatus::PendingFailure { mates, .. } = &item.status {
                if batch_set.contains(&item.pr) && mates.iter().any(|m| batch_set.contains(m)) {
                    to_clear.extend(mates.iter().copied());
                }
            }
        }
        to_clear.sort_by_key(|p| p.0);
        to_clear.dedup();
        for pr in to_clear {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                if matches!(item.status, QueueItemStatus::PendingFailure { .. }) {
                    item.status = QueueItemStatus::Pending;
                }
            }
        }
    }

    fn on_successor_batch_finished(
        &mut self,
        finished_prs: &[PullRequestId],
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        if self.inner.config.pending_failure_depth == 0 {
            return Ok(());
        }
        if pending_failure_group_matches(finished_prs, &self.inner.queue) {
            return Ok(());
        }
        let mut holds: Vec<(usize, u32)> = self
            .inner
            .queue
            .iter()
            .enumerate()
            .filter_map(|(idx, q)| match q.status {
                QueueItemStatus::PendingFailure {
                    hold_successors, ..
                } if hold_successors > 0 => Some((idx, hold_successors)),
                _ => None,
            })
            .collect();
        if holds.is_empty() {
            return Ok(());
        }
        for (_, hold) in &mut holds {
            *hold -= 1;
        }
        for (idx, hold) in holds {
            if let QueueItemStatus::PendingFailure {
                ref mut hold_successors,
                ..
            } = self.inner.queue[idx].status
            {
                *hold_successors = hold;
            }
        }
        self.try_release_pending_failure_groups(commands)
    }

    fn try_release_pending_failure_groups(
        &mut self,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        let mut seen = HashSet::new();
        let mut groups: Vec<(Vec<PullRequestId>, String, CiFailureKind)> = Vec::new();
        for q in &self.inner.queue {
            let QueueItemStatus::PendingFailure {
                hold_successors: 0,
                reason,
                kind,
                mates,
            } = &q.status
            else {
                continue;
            };
            if !predecessors_resolved(mates, &self.inner.queue) {
                continue;
            }
            let key = bisect_pass_key(mates);
            if seen.insert(key) {
                groups.push((mates.clone(), reason.clone(), *kind));
            }
        }
        for (mates, reason, kind) in groups {
            for pr in &mates {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                    item.status = QueueItemStatus::Pending;
                }
            }
            self.apply_batch_failure_resolution(None, &mates, reason, kind, None, None, commands)?;
        }
        Ok(())
    }

    fn maybe_launch_nway_full_retest(&mut self, commands: &mut Vec<EngineCommand>) {
        let Some(session) = self.inner.bisect.session.clone() else {
            return;
        };
        let minimum = if self.inner.config.solo_unknown_tip_validation {
            2
        } else {
            3
        };
        if session.full_retest_launched || session.original_prs.len() < minimum {
            return;
        }
        if !self.inner.bisect_segments.is_empty() {
            return;
        }
        let all_ready = session.original_prs.iter().all(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| {
                    matches!(
                        q.status,
                        QueueItemStatus::ReadyToMerge | QueueItemStatus::Merged
                    )
                })
        });
        if !all_ready {
            return;
        }
        let any_evicted = session.original_prs.iter().any(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| matches!(q.status, QueueItemStatus::Evicted { .. }))
        });
        if any_evicted {
            self.inner.bisect.clear_session();
            return;
        }
        for pr in &session.original_prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                item.status = QueueItemStatus::Pending;
            }
        }
        self.inner.bisect.session = Some(crate::bisect::BisectSession {
            full_retest_launched: true,
            ..session
        });
        self.start_probe_batch(
            self.inner
                .bisect
                .session
                .as_ref()
                .unwrap()
                .original_prs
                .clone(),
            commands,
        );
    }

    fn active_interaction_probe(&self) -> Option<BatchId> {
        self.inner
            .bisect
            .session
            .as_ref()?
            .interaction
            .as_ref()?
            .active
    }

    fn begin_interaction_investigation(
        &mut self,
        prs: &[PullRequestId],
        reason: String,
        commands: &mut Vec<EngineCommand>,
    ) {
        const MAX_PAIR_PROBES: usize = 10;
        if prs.len() <= 2 {
            self.hold_interaction(prs, &reason, commands);
            return;
        }
        let mut pairs: Vec<_> = prs
            .iter()
            .enumerate()
            .flat_map(|(index, &first)| prs[index + 1..].iter().map(move |&second| [first, second]))
            .collect();
        if let Some(session) = self.inner.bisect.session.as_ref() {
            let scores: HashMap<_, _> = session.pair_probe_scores.iter().copied().collect();
            let priority = |pair: &[PullRequestId; 2]| {
                pair.iter()
                    .map(|pr| scores.get(&pr.0).copied().unwrap_or(0.0))
                    .sum::<f64>()
            };
            pairs.sort_by(|left, right| priority(right).total_cmp(&priority(left)));
        }
        pairs.truncate(MAX_PAIR_PROBES);
        for item in &mut self.inner.queue {
            if prs.contains(&item.pr) {
                item.status = QueueItemStatus::BisectHeld;
            }
        }
        if let Some(session) = self.inner.bisect.session.as_mut() {
            session.reason = reason;
            session.interaction = Some(crate::bisect::InteractionInvestigation {
                pairs: pairs.into(),
                active: None,
            });
        }
    }

    fn finish_passing_interaction_probe(&mut self, batch: BatchId) -> Result<(), EngineError> {
        let row = self
            .inner
            .batches
            .iter_mut()
            .find(|row| row.id == batch)
            .ok_or(EngineError::UnknownBatch(batch))?;
        if let BatchStatus::Testing { revision } = &row.status {
            row.status = BatchStatus::Passed {
                revision: revision.clone(),
            };
        }
        for item in &mut self.inner.queue {
            if row.pull_requests.contains(&item.pr) {
                item.status = QueueItemStatus::BisectHeld;
            }
        }
        self.inner.ci_attempts.remove(&batch);
        if let Some(investigation) = self
            .inner
            .bisect
            .session
            .as_mut()
            .and_then(|s| s.interaction.as_mut())
        {
            investigation.active = None;
        }
        Ok(())
    }

    fn continue_interaction_investigation(&mut self, commands: &mut Vec<EngineCommand>) {
        let Some(session) = self.inner.bisect.session.as_ref() else {
            return;
        };
        let Some(investigation) = session.interaction.as_ref() else {
            return;
        };
        if let Some(batch) = investigation.active {
            if !self.inner.batches.iter().any(|row| {
                row.id == batch
                    && matches!(
                        row.status,
                        BatchStatus::Forming | BatchStatus::Testing { .. }
                    )
            }) {
                self.hold_interaction(
                    &session.original_prs.clone(),
                    "pair probe was interrupted",
                    commands,
                );
            }
            return;
        }
        if self.inner.queue_halted
            || !self.inner.ci_available
            || !self.inner.land_merge_pending.is_empty()
            || self.bisect_testing_batch_count() >= self.inner.config.max_parallel_bisect_batches
        {
            return;
        }
        let Some((index, pair)) =
            investigation
                .pairs
                .iter()
                .copied()
                .enumerate()
                .find(|(_, pair)| {
                    pair.iter().enumerate().all(|(index, pr)| {
                        self.pr_may_enter_bisect_probe(*pr)
                            && self.active_batch_for_pr(*pr).is_none()
                            && self
                                .inner
                                .queue
                                .iter()
                                .find(|item| item.pr == *pr)
                                .is_some_and(|item| {
                                    crate::deps::stack_dependencies_satisfied(
                                        item,
                                        &pair[..index],
                                        &self.inner.queue,
                                    )
                                })
                    })
                })
        else {
            self.hold_interaction(
                &session.original_prs.clone(),
                &session.reason.clone(),
                commands,
            );
            return;
        };
        let batch = self.create_probe_batch(pair.to_vec(), commands);
        if let Some(investigation) = self
            .inner
            .bisect
            .session
            .as_mut()
            .and_then(|s| s.interaction.as_mut())
        {
            investigation.pairs.remove(index);
            investigation.active = Some(batch);
        }
    }

    fn hold_interaction(
        &mut self,
        prs: &[PullRequestId],
        reason: &str,
        commands: &mut Vec<EngineCommand>,
    ) {
        self.inner.bisect.clear_session();
        self.clear_bisect_segments();
        let held = self.active_batch_members(prs);
        let newly_held = held
            .iter()
            .copied()
            .find(|pr| !self.inner.interaction_held.contains(pr));
        for &pr in &held {
            self.invalidate_batches_referencing_pr(pr);
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::BisectHeld;
            }
            self.inner.held_until_target_moves.insert(pr);
            self.inner.interaction_held.insert(pr);
        }
        if let Some(pr) = newly_held {
            let names = held
                .iter()
                .map(|pr| format!("#{}", pr.0))
                .collect::<Vec<_>>()
                .join(", ");
            commands.push(EngineCommand::NotifyUser {
                pr,
                reason: format!("Held {names} after a combined CI failure without an isolated culprit. {reason}"),
            });
        }
    }

    fn batch_failed(
        &mut self,
        batch: BatchId,
        reason: String,
        mut kind: CiFailureKind,
        culprit_belief: Option<coalesce_attribution::CulpritBelief>,
        failure_evidence: Option<&coalesce_attribution::LogOddsEvidence>,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        let revision = {
            let b = self
                .inner
                .batches
                .iter()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            match &b.status {
                BatchStatus::Testing { revision } => Some(revision.clone()),
                _ => None,
            }
        };

        if let Some(rev) = revision.as_ref() {
            self.inner
                .last_batch_test_revision
                .insert(batch, rev.clone());
        }

        if revision.is_some() && self.active_interaction_probe() == Some(batch) {
            let candidates = if self.inner.target_branch_red
                || matches!(kind, CiFailureKind::BrokenBase | CiFailureKind::Transient)
            {
                self.inner
                    .bisect
                    .session
                    .as_ref()
                    .map(|session| session.original_prs.clone())
                    .unwrap_or_default()
            } else {
                self.batch_pull_requests(batch)
            };
            self.abort_batch_stale(batch, &reason)?;
            if kind == CiFailureKind::BrokenBase {
                self.mark_target_red();
            }
            self.inner.ci_attempts.remove(&batch);
            self.hold_interaction(&candidates, &reason, commands);
            return Ok(());
        }

        if kind == CiFailureKind::Transient {
            let combined_retest = self.inner.bisect.session.as_ref().is_some_and(|session| {
                session.full_retest_launched
                    && self.inner.batches.iter().any(|row| {
                        row.id == batch
                            && row.is_bisect_probe
                            && bisect_pass_key(&row.pull_requests)
                                == bisect_pass_key(&session.original_prs)
                    })
            });
            if !combined_retest && self.inner.bisect.session.is_some() {
                self.inner.bisect.clear_session();
                self.clear_bisect_segments();
            }
        }

        if kind == CiFailureKind::Transient && self.inner.ci_available {
            if let Some(revision) = revision.clone() {
                let attempt = self.inner.ci_attempts.entry(batch).or_insert(0);
                *attempt += 1;
                if *attempt < self.inner.config.max_ci_attempts {
                    commands.push(EngineCommand::RunCi { batch, revision });
                    return Ok(());
                }
            }
            kind = CiFailureKind::Unknown;
        }

        if !self
            .inner
            .batches
            .iter()
            .any(|b| b.id == batch && matches!(b.status, BatchStatus::Testing { .. }))
        {
            return Ok(());
        }

        if self.inner.dependency_edited_batches.remove(&batch)
            && !self.batch_dependencies_satisfied(batch)
        {
            self.abort_batch_stale(
                batch,
                "updated dependencies were absent from the tested tree",
            )?;
            self.refresh_dependency_status();
            return Ok(());
        }
        if self.batch_merge_stack_has_evicted(batch) {
            self.abort_batch_stale(
                batch,
                &format!("ci failed with evicted pull request in merge stack: {reason}"),
            )?;
            return Ok(());
        }

        if self.batch_failure_blocked_by_testing_parallel_base(batch) {
            self.abort_batch_stale(
                batch,
                &format!(
                    "ci failed while parallel speculative base still testing elsewhere: {reason}"
                ),
            )?;
            self.on_successor_batch_finished(&self.batch_pull_requests(batch), commands)?;
            return Ok(());
        }

        if kind == CiFailureKind::BrokenBase || self.inner.target_branch_red {
            self.abort_batch_stale(batch, "target branch red; not blaming queued pull requests")?;
            self.inner.ci_attempts.remove(&batch);
            self.mark_target_red();
            return Ok(());
        }

        self.inner.confirming_isolated_failures.remove(&batch);
        let prs = self.active_batch_members(&self.batch_failure_attribution_prs(batch));
        let b = self
            .inner
            .batches
            .iter_mut()
            .find(|b| b.id == batch)
            .ok_or(EngineError::UnknownBatch(batch))?;
        b.status = BatchStatus::Failed {
            reason: reason.clone(),
        };
        self.release_failed_batch_queue_status(batch);
        if prs.is_empty() {
            return Ok(());
        }
        self.inner.ci_attempts.remove(&batch);

        let is_probe = self
            .inner
            .batches
            .iter()
            .find(|b| b.id == batch)
            .is_some_and(|b| b.is_bisect_probe);
        if !is_probe
            && self.inner.config.invalidate_parallel_behind_on_failure
            && self.inner.config.max_parallel_batches > 1
        {
            let failed_min = Self::earliest_queue_index(&prs, &self.inner.queue);
            self.invalidate_testing_batches_behind(failed_min);
        }

        if self.inner.bisect.session.as_ref().is_some_and(|session| {
            is_probe
                && session.full_retest_launched
                && session.interaction.is_none()
                && bisect_pass_key(&prs) == bisect_pass_key(&session.original_prs)
        }) {
            self.begin_interaction_investigation(&prs, reason, commands);
            return Ok(());
        }

        if should_hold_pending_failure(&self.inner, &prs, kind) {
            self.enter_pending_failure_hold(&prs, reason.clone(), kind);
            self.on_successor_batch_finished(&prs, commands)?;
            return Ok(());
        }

        if is_probe
            && self.inner.bisect.session.is_some()
            && self.bisect_probe_in_active_session(&prs)
        {
            if let Some(session) = self.inner.bisect.session.as_mut() {
                let probe_ids: Vec<u64> = prs.iter().map(|p| p.0).collect();
                session.belief = observe_probe_fail(&session.belief, &probe_ids);
                if prs.len() > 1 {
                    // Split this failed partition without discarding sibling partitions.
                    // Its members can all pass alone when the failure is an interaction.
                    session.score_driven = false;
                }
                let kind_for_resolution = session.kind;
                self.apply_batch_failure_resolution(
                    Some(batch),
                    &prs,
                    reason,
                    kind_for_resolution,
                    None,
                    None,
                    commands,
                )?;
                self.on_successor_batch_finished(&prs, commands)?;
                self.continue_bisect_queue(commands);
                self.resume_primary_bisect_when_foreign_idle(commands);
                return Ok(());
            }
        }

        self.apply_batch_failure_resolution(
            Some(batch),
            &prs,
            reason,
            kind,
            culprit_belief,
            failure_evidence,
            commands,
        )?;
        self.on_successor_batch_finished(&prs, commands)?;
        if is_probe && !self.bisect_probe_in_active_session(&prs) {
            self.continue_foreign_bisect_queue(commands);
        }
        self.resume_primary_bisect_when_foreign_idle(commands);
        Ok(())
    }

    fn release_failed_batch_queue_status(&mut self, batch_id: BatchId) {
        let members = self.batch_pull_requests(batch_id);
        for pr in members {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                if matches!(
                    item.status,
                    QueueItemStatus::InBatch { batch } if batch == batch_id
                ) {
                    item.status = QueueItemStatus::Pending;
                }
            }
        }
    }

    fn foreign_bisect_probe_active(&self) -> bool {
        self.inner.batches.iter().any(|b| {
            b.is_bisect_probe
                && matches!(b.status, BatchStatus::Forming | BatchStatus::Testing { .. })
                && !self.bisect_probe_in_active_session(&b.pull_requests)
        })
    }

    /// Start a queued foreign bisect segment when no foreign probe is in flight.
    fn kick_foreign_bisect_if_idle(&mut self, commands: &mut Vec<EngineCommand>) {
        if self.foreign_bisect_probe_active() {
            return;
        }
        if self.inner.foreign_bisect_segments.is_empty() {
            return;
        }
        self.continue_foreign_bisect_queue(commands);
    }

    /// Primary bisect session can stall while foreign bisect probes run; resume defer queue when foreign is idle.
    fn resume_primary_bisect_when_foreign_idle(&mut self, commands: &mut Vec<EngineCommand>) {
        if self.inner.bisect.session.is_none() {
            return;
        }
        if !self.inner.foreign_bisect_segments.is_empty() || self.foreign_bisect_probe_active() {
            return;
        }
        if self.bisect_testing_batch_count() > 0 {
            return;
        }
        self.continue_bisect_queue(commands);
    }

    fn enter_pending_failure_hold(
        &mut self,
        prs: &[PullRequestId],
        reason: String,
        kind: CiFailureKind,
    ) {
        let mates: Vec<_> = prs.to_vec();
        let hold = self.inner.config.pending_failure_depth;
        for pr in prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                item.status = QueueItemStatus::PendingFailure {
                    reason: reason.clone(),
                    kind,
                    hold_successors: hold,
                    mates: mates.clone(),
                };
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_batch_failure_resolution(
        &mut self,
        batch: Option<BatchId>,
        prs: &[PullRequestId],
        reason: String,
        kind: CiFailureKind,
        culprit_belief: Option<coalesce_attribution::CulpritBelief>,
        failure_evidence: Option<&coalesce_attribution::LogOddsEvidence>,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        let is_probe = batch.is_some_and(|id| {
            self.inner
                .batches
                .iter()
                .find(|b| b.id == id)
                .is_some_and(|b| b.is_bisect_probe)
        });
        // A PR is evicted only after it failed alone and the target passed that test: a
        // one-PR batch or probe always runs the target first.
        let _ = is_probe;
        let tip_validation = self.inner.config.solo_unknown_tip_validation;
        let (action, belief) = resolve_batch_failure_with_attribution(
            prs,
            &reason,
            kind,
            self.inner.config.batch_failure_policy,
            culprit_belief,
            failure_evidence,
            &self.inner.config.attribution,
            tip_validation,
        );
        self.apply_batch_failure_action(batch, action, prs, reason, kind, belief, commands)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_batch_failure_action(
        &mut self,
        batch: Option<BatchId>,
        action: BatchFailureAction,
        prs: &[PullRequestId],
        reason: String,
        kind: CiFailureKind,
        belief: coalesce_attribution::CulpritBelief,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        if self.inner.config.solo_unknown_tip_validation
            && matches!(&action, BatchFailureAction::Evict(evictions) | BatchFailureAction::FavorHead { evictions, .. } if !evictions.is_empty())
        {
            let candidates = self
                .inner
                .bisect
                .session
                .as_ref()
                .map(|session| session.original_prs.clone())
                .unwrap_or_else(|| prs.to_vec());
            self.hold_interaction(&candidates, &reason, commands);
            return Ok(());
        }
        match action {
            BatchFailureAction::Evict(evictions) => {
                if self.inner.bisect.session.is_none() {
                    self.clear_bisect_segments();
                }
                let any = !evictions.is_empty();
                for (pr, eviction_reason) in evictions {
                    for (evicted_pr, cascade_reason) in self.evict(pr, eviction_reason.clone())? {
                        commands.push(EngineCommand::NotifyEvicted {
                            pr: evicted_pr,
                            reason: cascade_reason,
                        });
                    }
                }
                self.record_batch_failure_outcome(any);
                if self.bisect_probe_in_active_session(prs) {
                    self.inner.bisect.clear_session();
                    self.continue_bisect_queue(commands);
                }
            }
            BatchFailureAction::FavorHead { head, evictions } => {
                let evicted_any = !evictions.is_empty();
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == head) {
                    item.status = QueueItemStatus::Pending;
                }
                for (pr, eviction_reason) in evictions {
                    for (evicted_pr, cascade_reason) in self.evict(pr, eviction_reason.clone())? {
                        commands.push(EngineCommand::NotifyEvicted {
                            pr: evicted_pr,
                            reason: cascade_reason,
                        });
                    }
                }
                self.record_batch_failure_outcome(evicted_any);
                self.inner.bisect.clear_session();
            }
            BatchFailureAction::Bisect { probe, defer } => {
                let batch_in_active_session = self.bisect_probe_in_active_session(prs);
                if self.inner.bisect.session.is_none() {
                    self.inner
                        .bisect
                        .start_session(prs.to_vec(), reason, kind, belief);
                }
                for segment in &defer {
                    for pr in segment {
                        if self.active_batch_for_pr(*pr).is_some() {
                            continue;
                        }
                        if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                            if matches!(
                                item.status,
                                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                            ) {
                                continue;
                            }
                            item.status = QueueItemStatus::BisectHeld;
                        }
                    }
                    if batch_in_active_session {
                        self.inner.bisect_segments.push_back(segment.clone());
                    } else {
                        self.inner
                            .foreign_bisect_segments
                            .push_back(segment.clone());
                    }
                }
                self.start_probe_batch(probe, commands);
            }
            BatchFailureAction::ValidateTip => {
                let Some(batch) = batch else {
                    self.start_probe_batch(prs.to_vec(), commands);
                    return Ok(());
                };
                let isolated = self.inner.batches.iter().any(|row| {
                    row.id == batch && row.speculative_base.is_empty() && row.pull_requests == prs
                });
                let dependencies_landed = prs.iter().all(|pr| {
                    self.inner
                        .queue
                        .iter()
                        .find(|q| q.pr == *pr)
                        .is_some_and(|item| {
                            stack_dependencies_satisfied(item, &[], &self.inner.queue)
                        })
                });
                if !isolated || !dependencies_landed {
                    self.start_probe_batch(prs.to_vec(), commands);
                    return Ok(());
                }
                // The target is already known red on this revision: no further target run;
                // hold the PR until the target changes (evict nobody).
                if self.target_known_red_by_run() {
                    for pr in prs {
                        if self.pr_is_terminal(*pr) {
                            continue;
                        }
                        if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                            item.status = QueueItemStatus::BisectHeld;
                        }
                        self.inner.held_until_target_moves.insert(*pr);
                        self.drop_from_bisect(*pr);
                    }
                    self.record_batch_failure_outcome(false);
                    return Ok(());
                }
                // Nothing built on the failed PR may land, and the PR is not retested, while the
                // target run is pending.
                for pr in prs {
                    self.invalidate_batches_referencing_pr(*pr);
                    if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                        if !matches!(
                            item.status,
                            QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                        ) {
                            item.status = QueueItemStatus::BisectHeld;
                        }
                    }
                    self.inner.awaiting_target_run.insert(*pr);
                }
                let base = self.inner.target_head_revision.clone();
                commands.push(EngineCommand::RunTipChecks {
                    batch,
                    base_revision: base,
                });
                self.record_batch_failure_outcome(false);
            }
        }
        Ok(())
    }

    fn hold_exhausted_target_validation(
        &mut self,
        batch: BatchId,
        reason: &str,
        commands: &mut Vec<EngineCommand>,
    ) {
        if let [pr] = self.batch_pull_requests(batch).as_slice() {
            if self.inner.awaiting_target_run.contains(pr) && !self.pr_is_terminal(*pr) {
                self.tip_validation_unknown(batch);
                self.inner.target_validation_held.insert(*pr);
                commands.push(EngineCommand::NotifyUser {
                    pr: *pr,
                    reason: reason.into(),
                });
            }
        }
    }

    /// No usable target result: evict nobody. The PR that failed alone leaves the bisect and
    /// waits for a new target revision rather than being retested on the same tip.
    fn tip_validation_unknown(&mut self, batch: BatchId) {
        let members = self.batch_pull_requests(batch);
        // A first shared failure still owns its testing slot while waiting for target CI.
        // Release it and discard speculative trees that include PRs we are about to hold.
        if let Some(row) = self.inner.batches.iter_mut().find(|row| {
            row.id == batch
                && !row.is_bisect_probe
                && matches!(row.status, BatchStatus::Testing { .. })
        }) {
            row.status = BatchStatus::Failed {
                reason: "target health could not be verified".into(),
            };
            for pr in &members {
                self.invalidate_batches_referencing_pr(*pr);
            }
        }
        for pr in members {
            self.inner.awaiting_target_run.remove(&pr);
            if self.pr_is_terminal(pr) {
                continue;
            }
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::BisectHeld;
            }
            self.inner.held_until_target_moves.insert(pr);
            self.drop_from_bisect(pr);
        }
    }

    fn tip_validation_complete(
        &mut self,
        batch: BatchId,
        batch_failed: Vec<String>,
        tip_failed: Vec<String>,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        let prs = self.batch_pull_requests(batch);
        let [pr] = prs.as_slice() else {
            return Ok(());
        };
        if !self.inner.awaiting_target_run.remove(pr) {
            return Ok(());
        }
        if self
            .inner
            .queue
            .iter()
            .find(|q| q.pr == *pr)
            .is_some_and(|item| !stack_dependencies_satisfied(item, &[], &self.inner.queue))
        {
            self.start_probe_batch(prs, commands);
            return Ok(());
        }
        let red_base = !batch_failed.is_empty()
            && batch_failed
                .iter()
                .all(|f| tip_failed.iter().any(|t| pytest_node_ids_equal(f, t)));
        if red_base {
            self.abort_batch_stale(batch, "tip validation: failures also on target branch")?;
            self.inner.ci_attempts.remove(&batch);
            self.mark_target_red();
            self.inner.target_red_by_run = Some(self.inner.target_head_revision.clone());
            for pr in self.batch_pull_requests(batch) {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::BisectHeld;
                        self.inner.held_until_target_moves.insert(pr);
                    }
                }
            }
            return Ok(());
        }
        if prs.len() == 1 {
            let reason: String =
                "tip validation: failure not reproduced on target branch alone".into();
            for pr in prs {
                let evictions = self.evict_confirmed_breaker(pr, reason.clone())?;
                if !evictions.is_empty() {
                    for waiting in transitive_dependents(&self.inner.queue, pr) {
                        if !self.pr_is_terminal(waiting) {
                            commands.push(EngineCommand::NotifyUser {
                                pr: waiting,
                                reason: format!("Waiting for rejected prerequisite #{} to land before testing this PR.", pr.0),
                            });
                        }
                    }
                }
                for (evicted_pr, cascade_reason) in evictions {
                    commands.push(EngineCommand::NotifyEvicted {
                        pr: evicted_pr,
                        reason: cascade_reason,
                    });
                }
            }
            self.record_batch_failure_outcome(true);
        }
        Ok(())
    }

    /// Halt on a red target until the target revision changes; nobody in the bisect is to
    /// blame, so the session ends and held PRs return to the queue.
    fn mark_target_red(&mut self) {
        self.inner.target_branch_red = true;
        self.inner.queue_halted = true;
        self.inner.target_red_revision = Some(self.inner.target_head_revision.clone());
        if self.inner.bisect.session.is_some() && self.bisect_testing_batch_count() == 0 {
            self.inner.bisect.clear_session();
            self.clear_bisect_segments();
            self.inner.foreign_bisect_segments.clear();
        }
    }

    fn target_known_red_by_run(&self) -> bool {
        self.inner.target_red_by_run.as_ref() == Some(&self.inner.target_head_revision)
    }

    fn clear_target_red(&mut self) {
        self.inner.target_branch_red = false;
        self.inner.queue_halted = false;
    }

    /// PRs whose own target run found the target red wait for a new target revision.
    fn release_held_for_red_target(&mut self) {
        self.inner.target_red_revision = None;
        let cyclic: BTreeSet<_> = self
            .inner
            .dependency_cycles
            .iter()
            .flatten()
            .copied()
            .collect();
        for item in &mut self.inner.queue {
            if !cyclic.contains(&item.pr)
                && !self.inner.flake_held.contains(&item.pr)
                && !self.inner.interaction_held.contains(&item.pr)
                && !self.inner.order_held.contains(&item.pr)
                && !self.inner.target_validation_held.contains(&item.pr)
                && self.inner.held_until_target_moves.contains(&item.pr)
                && item.status == QueueItemStatus::BisectHeld
            {
                item.status = QueueItemStatus::Pending;
            }
        }
        self.inner.held_until_target_moves.retain(|pr| {
            cyclic.contains(pr)
                || self.inner.flake_held.contains(pr)
                || self.inner.interaction_held.contains(pr)
                || self.inner.order_held.contains(pr)
                || self.inner.target_validation_held.contains(pr)
        });
    }

    fn update_dependency_cycles(
        &mut self,
        cycles: Vec<Vec<PullRequestId>>,
        commands: &mut Vec<EngineCommand>,
    ) {
        if self.inner.dependency_cycles == cycles {
            return;
        }
        let previously_held: BTreeSet<_> = self
            .inner
            .dependency_cycles
            .iter()
            .flatten()
            .copied()
            .collect();
        let cyclic: BTreeSet<_> = cycles.iter().flatten().copied().collect();
        for pr in cyclic.difference(&previously_held).copied() {
            self.invalidate_batches_referencing_pr(pr);
            self.inner.awaiting_target_run.remove(&pr);
            if let Some(item) = self.inner.queue.iter_mut().find(|item| item.pr == pr) {
                item.status = QueueItemStatus::BisectHeld;
                self.inner.held_until_target_moves.insert(pr);
                self.drop_from_bisect(pr);
            }
        }
        for pr in previously_held.difference(&cyclic) {
            if self.inner.flake_held.contains(pr)
                || self.inner.interaction_held.contains(pr)
                || self.inner.order_held.contains(pr)
                || self.inner.target_validation_held.contains(pr)
            {
                continue;
            }
            self.inner.held_until_target_moves.remove(pr);
            if let Some(item) = self
                .inner
                .queue
                .iter_mut()
                .find(|item| item.pr == *pr && item.status == QueueItemStatus::BisectHeld)
            {
                item.status = QueueItemStatus::WaitingForDependencies;
            }
        }
        for cycle in &cycles {
            if let Some(&pr) = cycle
                .first()
                .filter(|_| !self.inner.dependency_cycles.contains(cycle))
            {
                let names = cycle
                    .iter()
                    .map(|pr| format!("#{}", pr.0))
                    .collect::<Vec<_>>()
                    .join(", ");
                commands.push(EngineCommand::NotifyUser {
                    pr,
                    reason: format!("Held {names} because their `Depends-On` declarations form a cycle. Remove a dependency in that cycle to resume CI."),
                });
            }
        }
        self.inner.dependency_cycles = cycles;
        self.refresh_dependency_status();
    }

    /// An evicted PR leaves every bisect segment; with no segment left and no probe running,
    /// the bisect is over and normal formation may resume.
    fn drop_from_bisect(&mut self, pr: PullRequestId) {
        for segments in [
            &mut self.inner.bisect_segments,
            &mut self.inner.foreign_bisect_segments,
        ] {
            for segment in segments.iter_mut() {
                segment.retain(|p| *p != pr);
            }
            segments.retain(|segment| !segment.is_empty());
        }
        if self.inner.bisect_segments.is_empty()
            && self.inner.foreign_bisect_segments.is_empty()
            && self.bisect_testing_batch_count() == 0
            && self
                .inner
                .bisect
                .session
                .as_ref()
                .is_none_or(|session| session.interaction.is_none())
        {
            self.inner.bisect.clear_session();
        }
    }

    fn bisect_probe_in_active_session(&self, prs: &[PullRequestId]) -> bool {
        self.inner
            .bisect
            .session
            .as_ref()
            .is_none_or(|session| prs.iter().all(|p| session.original_prs.contains(p)))
    }

    fn release_bisect_holds_in_segments(&mut self) {
        for segment in &self.inner.bisect_segments {
            for pr in segment {
                if self.inner.awaiting_target_run.contains(pr)
                    || self.inner.held_until_target_moves.contains(pr)
                {
                    continue;
                }
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                    if matches!(item.status, QueueItemStatus::BisectHeld) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    fn clear_bisect_segments(&mut self) {
        self.release_bisect_holds_in_segments();
        self.inner.bisect_segments.clear();
    }

    fn continue_bisect_queue(&mut self, commands: &mut Vec<EngineCommand>) {
        while let Some(segment) = self.inner.bisect_segments.pop_front() {
            if segment.is_empty() {
                continue;
            }
            self.start_probe_batch(segment, commands);
            break;
        }
    }

    fn continue_foreign_bisect_queue(&mut self, commands: &mut Vec<EngineCommand>) {
        while let Some(segment) = self.inner.foreign_bisect_segments.pop_front() {
            if segment.is_empty() {
                continue;
            }
            self.start_probe_batch(segment, commands);
            break;
        }
    }

    fn bisect_idle_for_formation(&self) -> bool {
        self.inner.bisect_segments.is_empty()
            && self.inner.foreign_bisect_segments.is_empty()
            && self.forming_batch_id().is_none()
    }

    /// Parallel stack failure must not blame members while a speculative-base PR is still in CI.
    fn batch_failure_blocked_by_testing_parallel_base(&self, batch_id: BatchId) -> bool {
        let Some(batch) = self.inner.batches.iter().find(|b| b.id == batch_id) else {
            return false;
        };
        batch.speculative_base.iter().any(|pr| {
            !self.pr_is_terminal(*pr) && self.pr_is_member_of_testing_batch(*pr, Some(batch_id))
        })
    }

    fn pr_is_member_of_testing_batch(&self, pr: PullRequestId, except: Option<BatchId>) -> bool {
        self.inner.batches.iter().any(|b| {
            except.is_none_or(|id| b.id != id)
                && !b.is_bisect_probe
                && b.pull_requests.contains(&pr)
                && matches!(b.status, BatchStatus::Testing { .. })
        })
    }

    fn normal_testing_batch_count(&self) -> usize {
        self.inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }) && !b.is_bisect_probe)
            .count()
    }

    fn bisect_testing_batch_count(&self) -> usize {
        self.bisect_probe_batches_in_flight()
    }

    /// Bisect probes occupying parallel bisect capacity (forming through CI).
    fn bisect_probe_batches_in_flight(&self) -> usize {
        self.inner
            .batches
            .iter()
            .filter(|b| {
                b.is_bisect_probe
                    && matches!(b.status, BatchStatus::Forming | BatchStatus::Testing { .. })
            })
            .count()
    }

    fn pr_may_enter_bisect_probe(&self, pr: PullRequestId) -> bool {
        if self.pr_is_terminal(pr)
            || self.inner.held_until_target_moves.contains(&pr)
            || self.inner.awaiting_target_run.contains(&pr)
            || self
                .inner
                .queue
                .iter()
                .find(|q| q.pr == pr)
                .is_some_and(|item| evicted_dependency(item, &self.inner.queue).is_some())
        {
            return false;
        }
        if self.inner.land_merge_pending.contains(&pr) {
            return false;
        }
        if let Some(batch_id) = self.active_batch_for_pr(pr) {
            let on_probe = self
                .inner
                .batches
                .iter()
                .find(|b| b.id == batch_id)
                .is_some_and(|b| b.is_bisect_probe);
            if !on_probe {
                return false;
            }
        }
        true
    }

    fn batch_land_order_key(batch: &Batch, queue: &[QueueItem]) -> usize {
        Self::earliest_queue_index(&batch.pull_requests, queue)
    }

    fn pr_is_terminal(&self, pr: PullRequestId) -> bool {
        self.inner
            .queue
            .iter()
            .find(|q| q.pr == pr)
            .is_some_and(|q| {
                matches!(
                    q.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            })
    }

    fn batch_merge_stack_is_clean(&self, batch_id: BatchId) -> bool {
        !self.batch_merge_stack_has_evicted(batch_id)
    }

    fn batch_merge_stack_has_evicted(&self, batch_id: BatchId) -> bool {
        self.batch_merge_stack(batch_id).iter().any(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| matches!(q.status, QueueItemStatus::Evicted { .. }))
        })
    }

    fn active_batch_members(&self, prs: &[PullRequestId]) -> Vec<PullRequestId> {
        prs.iter()
            .copied()
            .filter(|pr| !self.pr_is_terminal(*pr))
            .collect()
    }

    fn earliest_queue_index(prs: &[PullRequestId], queue: &[QueueItem]) -> usize {
        prs.iter()
            .filter_map(|pr| queue.iter().position(|q| q.pr == *pr))
            .min()
            .unwrap_or(usize::MAX)
    }

    /// PRs considered when resolving CI failure (members plus active parallel base; not landed base).
    fn batch_failure_attribution_prs(&self, batch_id: BatchId) -> Vec<PullRequestId> {
        let Some(batch) = self.inner.batches.iter().find(|b| b.id == batch_id) else {
            return Vec::new();
        };
        let mut prs = batch.pull_requests.clone();
        for pr in &batch.speculative_base {
            let Some(item) = self.inner.queue.iter().find(|q| q.pr == *pr) else {
                continue;
            };
            if matches!(
                item.status,
                QueueItemStatus::Merged
                    | QueueItemStatus::Evicted { .. }
                    | QueueItemStatus::ReadyToLand { .. }
            ) {
                continue;
            }
            if !prs.contains(pr) {
                prs.push(*pr);
            }
        }
        prs
    }

    /// Queue order merge stack sent to VCS (`base` then `members`).
    fn batch_merge_stack(&self, batch_id: BatchId) -> Vec<PullRequestId> {
        let Some(batch) = self.inner.batches.iter().find(|b| b.id == batch_id) else {
            return Vec::new();
        };
        let in_batch: HashSet<PullRequestId> = batch.queue_scope_prs().into_iter().collect();
        self.inner
            .queue
            .iter()
            .filter(|q| in_batch.contains(&q.pr) && !self.pr_is_terminal(q.pr))
            .map(|q| q.pr)
            .collect()
    }

    fn batch_dependencies_satisfied(&self, batch: BatchId) -> bool {
        let stack = self.batch_merge_stack(batch);
        stack.iter().enumerate().all(|(index, pr)| {
            self.inner
                .queue
                .iter()
                .find(|item| item.pr == *pr)
                .is_some_and(|item| {
                    stack_dependencies_satisfied(item, &stack[..index], &self.inner.queue)
                })
        })
    }

    fn batch_references_pr(batch: &Batch, pr: PullRequestId) -> bool {
        batch.speculative_base.contains(&pr) || batch.pull_requests.contains(&pr)
    }

    /// Passed/testing batches that included `pr` in tree or membership are no longer valid.
    fn abort_batch_stale(&mut self, batch_id: BatchId, reason: &str) -> Result<(), EngineError> {
        self.inner.confirming_isolated_failures.remove(&batch_id);
        self.inner.dependency_edited_batches.remove(&batch_id);
        let members = self.batch_pull_requests(batch_id);
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.status = BatchStatus::Failed {
                reason: reason.to_owned(),
            };
            batch.land_dispatched = false;
        }
        for p in members {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                if !matches!(
                    item.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                ) {
                    item.status = QueueItemStatus::Pending;
                }
            }
        }
        Ok(())
    }

    fn invalidate_batches_referencing_pr(&mut self, pr: PullRequestId) {
        let stale: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| {
                !b.is_bisect_probe
                    && Self::batch_references_pr(b, pr)
                    && matches!(
                        b.status,
                        BatchStatus::Forming
                            | BatchStatus::Testing { .. }
                            | BatchStatus::Passed { .. }
                    )
            })
            .map(|b| b.id)
            .collect();
        for batch_id in stale {
            let members = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: format!("stale after pull request {} left the queue", pr.0),
                };
                batch.land_dispatched = false;
            }
            for p in members {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    /// Another batch owned the same member PR (double-booking); not used for speculative-base overlap.
    fn invalidate_batches_sharing_member_except(
        &mut self,
        pr: PullRequestId,
        except: Option<BatchId>,
        protect_members: &[PullRequestId],
    ) {
        let stale: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| {
                except.is_none_or(|id| b.id != id)
                    && !b.is_bisect_probe
                    && b.pull_requests.contains(&pr)
                    && matches!(
                        b.status,
                        BatchStatus::Forming
                            | BatchStatus::Testing { .. }
                            | BatchStatus::Passed { .. }
                    )
            })
            .map(|b| b.id)
            .collect();
        for batch_id in stale {
            let members = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: format!("stale after pull request {} left the queue", pr.0),
                };
                batch.land_dispatched = false;
            }
            for p in members {
                if protect_members.contains(&p) {
                    continue;
                }
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    fn invalidate_testing_batches_behind(&mut self, failed_min_index: usize) {
        let testing_ids: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }) && !b.is_bisect_probe)
            .filter(|b| {
                Self::earliest_queue_index(&b.queue_scope_prs(), &self.inner.queue)
                    > failed_min_index
            })
            .map(|b| b.id)
            .collect();
        for batch_id in testing_ids {
            let prs = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: "invalidated by earlier parallel batch failure".into(),
                };
            }
            for p in prs {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    fn start_probe_batch(
        &mut self,
        pull_requests: Vec<PullRequestId>,
        commands: &mut Vec<EngineCommand>,
    ) {
        let original = pull_requests.clone();
        let mut candidates = std::collections::BTreeSet::from_iter(pull_requests);
        for &pr in &original {
            let mut unresolved = vec![pr];
            while let Some(candidate) = unresolved.pop() {
                let Some(item) = self.inner.queue.iter().find(|q| q.pr == candidate) else {
                    continue;
                };
                for &dependency in &item.depends_on {
                    if !self.pr_is_terminal(dependency) && candidates.insert(dependency) {
                        unresolved.push(dependency);
                    }
                }
            }
        }
        let mut pull_requests = Vec::new();
        for item in &self.inner.queue {
            if !candidates.contains(&item.pr) || !self.pr_may_enter_bisect_probe(item.pr) {
                continue;
            }
            // A passing prerequisite must go through ordinary landing CI. Substituting
            // its cached solo pass again leaves the selected dependent untested and
            // replays the same bisect segment. The dependent can run once it lands.
            if !original.contains(&item.pr) && item.status == QueueItemStatus::ReadyToMerge {
                continue;
            }
            if stack_dependencies_satisfied(item, &pull_requests, &self.inner.queue) {
                // Keep a prerequisite probe isolated when the selected PR needs it.
                if original.contains(&item.pr) {
                    pull_requests.push(item.pr);
                } else {
                    pull_requests = vec![item.pr];
                    break;
                }
            }
        }
        if pull_requests.is_empty() {
            // Retry later only PRs still in the queue; an evicted or merged PR leaves the bisect.
            let waiting: Vec<PullRequestId> = original
                .into_iter()
                .filter(|pr| {
                    !self.pr_is_terminal(*pr)
                        && !self.inner.held_until_target_moves.contains(pr)
                        && !self.inner.awaiting_target_run.contains(pr)
                        && self
                            .inner
                            .queue
                            .iter()
                            .find(|q| q.pr == *pr)
                            .is_some_and(|item| {
                                stack_dependencies_satisfied(item, &[], &self.inner.queue)
                            })
                })
                .collect();
            if !waiting.is_empty() {
                self.inner.bisect_segments.push_back(waiting);
            }
            return;
        }
        if self.inner.bisect.has_cached_pass(&pull_requests) {
            let _ = self.apply_cached_probe_pass(pull_requests, commands);
            return;
        }
        if self.inner.queue_halted || !self.inner.ci_available {
            if !pull_requests.is_empty() && (self.inner.queue_halted || !self.inner.ci_available) {
                self.inner.bisect_segments.push_front(pull_requests);
            }
            return;
        }
        if self.bisect_testing_batch_count() >= self.inner.config.max_parallel_bisect_batches {
            self.inner.bisect_segments.push_front(pull_requests);
            return;
        }
        if pull_requests
            .iter()
            .any(|pr| self.active_batch_for_pr(*pr).is_some())
        {
            self.inner.bisect_segments.push_front(pull_requests);
            return;
        }

        self.create_probe_batch(pull_requests, commands);
    }

    fn create_probe_batch(
        &mut self,
        pull_requests: Vec<PullRequestId>,
        commands: &mut Vec<EngineCommand>,
    ) -> BatchId {
        let batch_id = BatchId(self.inner.next_batch_id);
        self.inner.next_batch_id += 1;

        for pr in &pull_requests {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                match item.status {
                    QueueItemStatus::Evicted { .. } | QueueItemStatus::Merged => {}
                    _ => item.status = QueueItemStatus::InBatch { batch: batch_id },
                }
            }
        }

        self.inner.batches.push(Batch {
            id: batch_id,
            pull_requests: pull_requests.clone(),
            speculative_base: Vec::new(),
            status: BatchStatus::Forming,
            formation_closed: false,
            is_bisect_probe: true,
            start_dispatched: false,
            land_dispatched: false,
            tested_base_revision: None,
        });

        self.emit_start_batch(batch_id, pull_requests, commands);
        batch_id
    }

    fn apply_cached_probe_pass(
        &mut self,
        pull_requests: Vec<PullRequestId>,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        let batch_id = BatchId(self.inner.next_batch_id);
        self.inner.next_batch_id += 1;
        self.inner.batches.push(Batch {
            id: batch_id,
            pull_requests: pull_requests.clone(),
            speculative_base: Vec::new(),
            status: BatchStatus::Passed {
                revision: crate::ids::Revision("cached-probe".into()),
            },
            formation_closed: true,
            is_bisect_probe: true,
            start_dispatched: true,
            land_dispatched: false,
            tested_base_revision: None,
        });
        for pr in &pull_requests {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                if !matches!(
                    item.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                ) {
                    item.status = QueueItemStatus::ReadyToMerge;
                }
            }
        }
        self.continue_bisect_queue(commands);
        self.maybe_launch_nway_full_retest(commands);
        Ok(())
    }

    fn release_orphaned_foreign_bisect_holds(&mut self, commands: &mut Vec<EngineCommand>) {
        if self.bisect_testing_batch_count() > 0 || !self.inner.foreign_bisect_segments.is_empty() {
            return;
        }
        let session_originals: HashSet<PullRequestId> = self
            .inner
            .bisect
            .session
            .as_ref()
            .map(|s| s.original_prs.iter().copied().collect())
            .unwrap_or_default();
        let mut promoted = false;
        for item in &mut self.inner.queue {
            if matches!(item.status, QueueItemStatus::BisectHeld)
                && !session_originals.contains(&item.pr)
                && !self.inner.awaiting_target_run.contains(&item.pr)
                && !self.inner.held_until_target_moves.contains(&item.pr)
            {
                item.status = QueueItemStatus::Pending;
                promoted = true;
            }
        }
        if promoted {
            self.maybe_start_batch(commands);
        }
    }

    fn session_bisect_in_flight(&self) -> bool {
        let Some(session) = self.inner.bisect.session.as_ref() else {
            return false;
        };
        let originals: HashSet<PullRequestId> = session.original_prs.iter().copied().collect();
        if session.interaction.is_some() {
            return true;
        }
        if !self.inner.bisect_segments.is_empty() || !self.inner.foreign_bisect_segments.is_empty()
        {
            return true;
        }
        self.inner.batches.iter().any(|b| {
            b.is_bisect_probe
                && matches!(b.status, BatchStatus::Forming | BatchStatus::Testing { .. })
                && b.pull_requests.iter().any(|pr| originals.contains(pr))
        })
    }

    /// Innocent bisect probes re-enter normal batch formation (no bare merge).
    fn drain_ready_to_merge_probes(&mut self, commands: &mut Vec<EngineCommand>) {
        self.release_orphaned_foreign_bisect_holds(commands);
        if self.bisect_testing_batch_count() > 0 || self.session_bisect_in_flight() {
            return;
        }
        if self.inner.bisect.session.is_some() {
            self.inner.bisect.clear_session();
        }
        let mut promoted = false;
        for item in &mut self.inner.queue {
            if self.inner.awaiting_target_run.contains(&item.pr)
                || self.inner.held_until_target_moves.contains(&item.pr)
            {
                continue;
            }
            match item.status {
                QueueItemStatus::ReadyToMerge | QueueItemStatus::BisectHeld => {
                    item.status = QueueItemStatus::Pending;
                    promoted = true;
                }
                _ => {}
            }
        }
        if promoted {
            self.maybe_start_batch(commands);
        }
    }

    fn mark_merged(&mut self, pr: PullRequestId) -> Result<(), EngineError> {
        let item = self
            .inner
            .queue
            .iter_mut()
            .find(|q| q.pr == pr)
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        item.status = QueueItemStatus::Merged;
        self.inner.held_until_target_moves.remove(&pr);
        self.inner.flake_held.remove(&pr);
        self.inner.interaction_held.remove(&pr);
        self.inner.order_held.remove(&pr);
        self.inner.target_validation_held.remove(&pr);
        self.inner.awaiting_target_run.remove(&pr);
        self.refresh_dependency_status();
        self.finish_landed_batch_if_complete(pr);
        self.close_terminal_passed_batches();
        self.refresh_land_merge_pending();
        Ok(())
    }

    fn finish_landed_batch_if_complete(&mut self, merged_pr: PullRequestId) {
        let Some(batch) = self
            .inner
            .batches
            .iter()
            .find(|b| b.land_dispatched && b.pull_requests.contains(&merged_pr))
        else {
            return;
        };
        let batch_id = batch.id;
        let all_merged = batch.pull_requests.iter().all(|pr| {
            self.inner
                .queue
                .iter()
                .find(|q| q.pr == *pr)
                .is_some_and(|q| matches!(q.status, QueueItemStatus::Merged))
        });
        if !all_merged {
            return;
        }
        if let Some(batch) = self.inner.batches.iter().find(|b| b.id == batch_id) {
            if let BatchStatus::Passed { revision } = &batch.status {
                self.inner.target_head_revision = revision.clone();
            }
        }
    }

    fn invalidate_testing_batches_after_land(&mut self, merged_pr: PullRequestId) {
        let landed_id = self
            .inner
            .batches
            .iter()
            .find(|b| b.land_dispatched && b.pull_requests.contains(&merged_pr))
            .map(|b| b.id);
        let Some(landed_id) = landed_id else {
            return;
        };
        let stale: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| {
                b.id != landed_id
                    && matches!(b.status, BatchStatus::Testing { .. })
                    && !b.is_bisect_probe
                    && Self::batch_references_pr(b, merged_pr)
            })
            .map(|b| b.id)
            .collect();
        for batch_id in stale {
            let prs = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: "stale after earlier batch landed".into(),
                };
                batch.land_dispatched = false;
            }
            for p in prs {
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == p) {
                    if !matches!(
                        item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        item.status = QueueItemStatus::Pending;
                    }
                }
            }
        }
    }

    fn batch_flake_retry(
        &mut self,
        batch: BatchId,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        self.inner.bisect.clear_session();
        self.clear_bisect_segments();
        let Some(revision) = self.inner.last_batch_test_revision.get(&batch).cloned() else {
            return Ok(());
        };
        let pull_requests: Vec<PullRequestId> = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            b.status = BatchStatus::Testing {
                revision: revision.clone(),
            };
            b.pull_requests.clone()
        };
        let pull_requests: Vec<PullRequestId> = pull_requests
            .into_iter()
            .filter(|pr| !self.pr_is_terminal(*pr))
            .collect();
        for pr in pull_requests {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::InBatch { batch };
            }
        }
        self.inner.ci_attempts.remove(&batch);
        commands.push(EngineCommand::RunCi { batch, revision });
        Ok(())
    }

    /// Remove a PR from a forming batch after VCS could not build the combined tree.
    fn batch_tree_conflict(
        &mut self,
        batch: BatchId,
        drop_pr: PullRequestId,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        if self.active_interaction_probe() == Some(batch) {
            let candidates = self
                .inner
                .bisect
                .session
                .as_ref()
                .map(|s| s.original_prs.clone())
                .unwrap_or_default();
            self.abort_batch_stale(batch, "pair tree could not be built")?;
            self.hold_interaction(&candidates, "pair tree could not be built", commands);
            return Ok(());
        }
        let remaining = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            if !matches!(b.status, BatchStatus::Forming) {
                return Err(EngineError::BatchNotForming(batch));
            }
            if !b.pull_requests.contains(&drop_pr) {
                return Err(EngineError::UnknownPullRequest(drop_pr));
            }
            b.pull_requests.retain(|p| *p != drop_pr);
            b.pull_requests.clone()
        };

        if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == drop_pr) {
            item.status = QueueItemStatus::Pending;
        }
        if !self.inner.tree_conflict_notified.contains(&drop_pr) {
            self.inner.tree_conflict_notified.insert(drop_pr);
            commands.push(EngineCommand::NotifyUser {
                pr: drop_pr,
                reason: "Requeued after a tree conflict with another PR in the batch.".into(),
            });
        }

        if remaining.is_empty() {
            self.inner.batches.retain(|b| b.id != batch);
        } else if let Some(b) = self.inner.batches.iter_mut().find(|b| b.id == batch) {
            b.start_dispatched = false;
            b.formation_closed = false;
            self.emit_start_batch(batch, remaining, commands);
        }
        Ok(())
    }

    fn flush_batch_formation(
        &mut self,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
        self.fill_forming_batch();
        if let Some(batch_id) = self.forming_batch_id() {
            let pull_requests = self.batch_pull_requests(batch_id);
            if !pull_requests.is_empty() {
                self.emit_start_batch(batch_id, pull_requests, commands);
            }
        }
        Ok(())
    }

    fn forming_batch_id(&self) -> Option<BatchId> {
        self.inner
            .batches
            .iter()
            .find(|b| b.status == BatchStatus::Forming)
            .map(|b| b.id)
    }

    fn batch_pull_requests(&self, batch: BatchId) -> Vec<PullRequestId> {
        self.inner
            .batches
            .iter()
            .find(|b| b.id == batch)
            .map(|b| b.pull_requests.clone())
            .unwrap_or_default()
    }

    fn effective_batch_capacity(
        batch_prs: &[PullRequestId],
        queue: &[QueueItem],
        config_max: usize,
    ) -> usize {
        if batch_prs.iter().any(|pr| {
            queue
                .iter()
                .find(|q| q.pr == *pr)
                .and_then(|q| q.max_batch_size_override)
                == Some(1)
        }) {
            return 1;
        }
        batch_prs
            .iter()
            .filter_map(|pr| queue.iter().find(|q| q.pr == *pr))
            .filter_map(|q| q.max_batch_size_override)
            .min()
            .map(|n| n.min(config_max))
            .unwrap_or(config_max)
    }

    fn lane_for_batch(batch_prs: &[PullRequestId], queue: &[QueueItem]) -> String {
        batch_prs
            .first()
            .and_then(|pr| queue.iter().find(|q| q.pr == *pr))
            .map(|q| q.lane.clone())
            .unwrap_or_default()
    }

    /// Pull waiting PRs into the forming batch up to `max_batch_size`.
    fn fill_forming_batch(&mut self) {
        let Some(batch_id) = self.forming_batch_id() else {
            return;
        };
        if self
            .inner
            .batches
            .iter()
            .find(|b| b.id == batch_id)
            .is_some_and(|b| b.formation_closed)
        {
            return;
        }
        loop {
            let batch_prs = self.batch_pull_requests(batch_id);
            let capacity = Self::effective_batch_capacity(
                &batch_prs,
                &self.inner.queue,
                self.inner.config.max_batch_size,
            );
            let current_len = batch_prs.len();
            if current_len >= capacity {
                break;
            }
            let lane = Self::lane_for_batch(&batch_prs, &self.inner.queue);
            let Some(pr) = self
                .inner
                .queue
                .iter()
                .find(|q| {
                    self.may_join_batch_formation(q.pr)
                        && q.lane == lane
                        && q.max_batch_size_override != Some(1)
                        // A prerequisite that passed alone must land before its dependent
                        // rejoins it. Otherwise landing formation recreates the failed stack.
                        && !q.depends_on.iter().any(|dependency| {
                            batch_prs.contains(dependency)
                                && self.inner.bisect.has_cached_pass(&[*dependency])
                        })
                        && batch_dependencies_satisfied(q.pr, &batch_prs, &self.inner.queue)
                })
                .map(|q| q.pr)
            else {
                break;
            };
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.pull_requests.push(pr);
            }
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::InBatch { batch: batch_id };
            }
        }
    }

    fn emit_start_batch(
        &mut self,
        batch_id: BatchId,
        pull_requests: Vec<PullRequestId>,
        commands: &mut Vec<EngineCommand>,
    ) {
        let allowed = self
            .inner
            .batches
            .iter()
            .find(|b| b.id == batch_id)
            .is_some_and(|batch| {
                !batch.start_dispatched && matches!(batch.status, BatchStatus::Forming)
            });
        if !allowed || !self.inner.land_merge_pending.is_empty() {
            return;
        }
        let pull_requests = dedupe_pull_requests(pull_requests);
        let base_revision = self.inner.target_head_revision.clone();
        {
            let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) else {
                return;
            };
            batch.formation_closed = true;
            batch.start_dispatched = true;
            batch.pull_requests = pull_requests;
        }
        let merge_stack = self.batch_merge_stack(batch_id);
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.tested_base_revision = Some(base_revision.clone());
        }
        commands.push(EngineCommand::StartBatch {
            batch: batch_id,
            pull_requests: merge_stack,
            base_revision,
        });
    }

    /// Parallel CI: new batch `members` = next pending PR; `speculative_base` = earlier active PRs in tree.
    fn parallel_speculative_partition(
        &self,
        lane: &str,
        head_pr: PullRequestId,
    ) -> Option<(Vec<PullRequestId>, Vec<PullRequestId>)> {
        if self.inner.config.max_parallel_batches <= 1 {
            return None;
        }
        let mut base = Vec::new();
        for item in &self.inner.queue {
            if item.lane != lane {
                continue;
            }
            if item.pr == head_pr {
                break;
            }
            if self.inner.held_until_target_moves.contains(&item.pr)
                || self.inner.awaiting_target_run.contains(&item.pr)
            {
                continue;
            }
            match item.status {
                QueueItemStatus::Evicted { .. } | QueueItemStatus::Merged => {}
                QueueItemStatus::Pending => {}
                _ => base.push(item.pr),
            }
        }
        Some((base, vec![head_pr]))
    }

    fn batch_is_active(&self, batch_id: BatchId) -> bool {
        self.inner
            .batches
            .iter()
            .find(|b| b.id == batch_id)
            .is_some_and(|b| {
                matches!(
                    b.status,
                    BatchStatus::Forming | BatchStatus::Testing { .. } | BatchStatus::Passed { .. }
                )
            })
    }

    /// Batch still owning this PR (forming, testing, passed, or awaiting land ack).
    fn active_batch_for_pr(&self, pr: PullRequestId) -> Option<BatchId> {
        let item = self.inner.queue.iter().find(|q| q.pr == pr)?;
        match &item.status {
            QueueItemStatus::InBatch { batch } if self.batch_is_active(*batch) => Some(*batch),
            QueueItemStatus::ReadyToLand { batch } => Some(*batch),
            _ => None,
        }
    }

    fn assign_pull_requests_to_batch(
        &mut self,
        batch_id: BatchId,
        pull_requests: &[PullRequestId],
    ) {
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.pull_requests = pull_requests.to_vec();
        }
        for pr in pull_requests {
            if let Some(live) = self.active_batch_for_pr(*pr) {
                if live != batch_id {
                    continue;
                }
            }
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                if matches!(item.status, QueueItemStatus::ReadyToLand { .. }) {
                    continue;
                }
                if matches!(
                    item.status,
                    QueueItemStatus::Pending | QueueItemStatus::ReadyToMerge
                ) {
                    item.status = QueueItemStatus::InBatch { batch: batch_id };
                }
            }
        }
    }

    fn may_join_batch_formation(&self, pr: PullRequestId) -> bool {
        self.active_batch_for_pr(pr).is_none()
            && self
                .inner
                .queue
                .iter()
                .find(|q| q.pr == pr)
                .is_some_and(|q| {
                    !matches!(q.status, QueueItemStatus::ReadyToLand { .. })
                        && matches!(
                            q.status,
                            QueueItemStatus::Pending | QueueItemStatus::ReadyToMerge
                        )
                })
    }

    fn maybe_start_batch(&mut self, commands: &mut Vec<EngineCommand>) {
        if self.inner.queue_halted || !self.inner.ci_available {
            return;
        }
        if self.forming_batch_id().is_some() {
            self.fill_forming_batch();
            if let Some(batch_id) = self.forming_batch_id() {
                let pull_requests = self.batch_pull_requests(batch_id);
                let cap = Self::effective_batch_capacity(
                    &pull_requests,
                    &self.inner.queue,
                    self.inner.config.max_batch_size,
                );
                if pull_requests.len() >= cap {
                    self.emit_start_batch(batch_id, pull_requests, commands);
                }
            }
            return;
        }

        if self.normal_testing_batch_count() >= self.inner.config.max_parallel_batches {
            return;
        }

        let pending: Vec<_> = self
            .inner
            .queue
            .iter()
            .filter(|q| {
                self.active_batch_for_pr(q.pr).is_none()
                    && matches!(
                        q.status,
                        QueueItemStatus::Pending | QueueItemStatus::ReadyToMerge
                    )
                    && batch_dependencies_satisfied(q.pr, &[], &self.inner.queue)
            })
            .map(|q| q.pr)
            .take(1)
            .collect();

        if pending.is_empty() {
            return;
        }

        let batch_id = BatchId(self.inner.next_batch_id);
        self.inner.next_batch_id += 1;
        let pr = pending[0];
        let lane = self
            .inner
            .queue
            .iter()
            .find(|q| q.pr == pr)
            .map(|q| q.lane.clone())
            .unwrap_or_default();

        let parallel_partition = self.parallel_speculative_partition(&lane, pr);
        let used_parallel_stack = parallel_partition.is_some();
        let (speculative_base, members) =
            parallel_partition.unwrap_or_else(|| (Vec::new(), vec![pr]));

        self.inner.batches.push(Batch {
            id: batch_id,
            pull_requests: members.clone(),
            speculative_base: speculative_base.clone(),
            status: BatchStatus::Forming,
            formation_closed: false,
            is_bisect_probe: false,
            start_dispatched: false,
            land_dispatched: false,
            tested_base_revision: None,
        });
        self.assign_pull_requests_to_batch(batch_id, &members);

        if used_parallel_stack {
            self.emit_start_batch(batch_id, members, commands);
        } else {
            self.fill_forming_batch();
            if let Some(batch_id) = self.forming_batch_id() {
                let pull_requests = self.batch_pull_requests(batch_id);
                let cap = Self::effective_batch_capacity(
                    &pull_requests,
                    &self.inner.queue,
                    self.inner.config.max_batch_size,
                );
                if pull_requests.len() >= cap {
                    self.emit_start_batch(batch_id, pull_requests, commands);
                }
            }
        }
    }
}

fn pending_failure_group_matches(finished: &[PullRequestId], queue: &[QueueItem]) -> bool {
    let mut finished: Vec<_> = finished.to_vec();
    finished.sort_by_key(|p| p.0);
    for item in queue {
        let QueueItemStatus::PendingFailure { mates, .. } = &item.status else {
            continue;
        };
        let mut mates_sorted: Vec<_> = mates.to_vec();
        mates_sorted.sort_by_key(|p| p.0);
        if mates_sorted == finished {
            return true;
        }
    }
    false
}

fn predecessors_resolved(mates: &[PullRequestId], queue: &[QueueItem]) -> bool {
    let Some(earliest) = mates
        .iter()
        .filter_map(|pr| queue.iter().position(|q| q.pr == *pr))
        .min()
    else {
        return false;
    };
    queue[..earliest].iter().all(|q| {
        matches!(
            q.status,
            QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
        )
    })
}

fn should_hold_pending_failure(
    inner: &EngineSnapshot,
    prs: &[PullRequestId],
    kind: CiFailureKind,
) -> bool {
    if inner.config.pending_failure_depth == 0 || prs.len() <= 1 {
        return false;
    }
    if !matches!(kind, CiFailureKind::Unknown) {
        return false;
    }
    if prs.iter().any(|pr| {
        inner
            .queue
            .iter()
            .find(|q| q.pr == *pr)
            .is_some_and(|q| matches!(q.status, QueueItemStatus::PendingFailure { .. }))
    }) {
        return false;
    }
    matches!(
        resolve_batch_failure_with_attribution(
            prs,
            "",
            kind,
            inner.config.batch_failure_policy,
            None,
            None,
            &inner.config.attribution,
            inner.config.solo_unknown_tip_validation,
        )
        .0,
        BatchFailureAction::Bisect { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Revision;

    #[test]
    fn enqueue_starts_batch_and_emits_start_command() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_parallel_batches: 1,
            batch_failure_policy: BatchFailurePolicy::EvictAll,
            max_ci_attempts: 1,
            max_consecutive_batch_failures: 0,
            ..EngineConfig::default()
        });

        let result = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .expect("enqueue");

        assert_eq!(result.commands.len(), 1);
        assert!(matches!(
            result.commands[0],
            EngineCommand::StartBatch { .. }
        ));
        assert!(matches!(
            result.snapshot.queue[0].status,
            QueueItemStatus::InBatch { .. }
        ));
    }

    #[test]
    fn priority_enqueue_orders_hotfix_first() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            max_parallel_batches: 1,
            max_ci_attempts: 1,
            ..EngineConfig::default()
        });
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(2),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(99),
                priority: 100,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        let order: Vec<_> = engine.snapshot().queue.iter().map(|q| q.pr).collect();
        assert_eq!(
            order,
            vec![PullRequestId(99), PullRequestId(1), PullRequestId(2)]
        );
    }

    #[test]
    fn batch_tree_conflict_tail_requeues_then_lands() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            max_parallel_batches: 1,
            max_ci_attempts: 1,
            ..EngineConfig::default()
        });
        for pr in [1u64, 2] {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine
            .step(EngineEvent::BatchTreeConflict {
                batch: BatchId(0),
                drop_pr: PullRequestId(2),
                reason: "conflict".into(),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("tip+1".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();
        engine
            .step(EngineEvent::MergeSucceeded {
                pr: PullRequestId(1),
            })
            .unwrap();
        let tail_batch = engine
            .snapshot()
            .batches
            .iter()
            .find(|b| b.pull_requests == vec![PullRequestId(2)])
            .map(|b| b.id)
            .expect("tail batch");
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: tail_batch,
                revision: Revision("tip+2".into()),
            })
            .unwrap();
    }

    #[test]
    fn circular_dep_enqueue_rejected() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![PullRequestId(2)],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        let err = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(2),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![PullRequestId(1)],
                lane: String::new(),
                arm_generation: 1,
                max_batch_size_override: None,
            })
            .expect_err("cycle");
        assert_eq!(
            err,
            EngineError::InvalidTransition("depends_on would create a cycle".into())
        );
    }

    /// The target run for a failed one-PR batch passes: the failure is the PR's own.
    fn target_passes(engine: &mut Engine, batch: BatchId) -> StepResult {
        engine
            .step(EngineEvent::TipValidationComplete {
                batch,
                batch_failed: vec![],
                tip_failed: vec![],
            })
            .unwrap()
    }

    /// Five PRs in one failed batch; `probe_fails` decides each probe; returns probes run.
    fn drive_bisect_of_five(
        engine: &mut Engine,
        probe_fails: impl Fn(&[PullRequestId]) -> bool,
        tip_failed: Vec<String>,
    ) -> usize {
        for pr in 1u64..=5 {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine.step(EngineEvent::FlushBatchFormation).unwrap();
        let first = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: first,
                revision: Revision("all".into()),
            })
            .unwrap();
        let failed = |batch| EngineEvent::BatchCiFailed {
            batch,
            reason: "tests/t.py::t".into(),
            kind: CiFailureKind::Unknown,
            culprit_belief: None,
            failure_evidence: None,
        };
        engine.step(failed(first)).unwrap();
        let mut probes = 0;
        loop {
            let next = engine
                .snapshot()
                .batches
                .iter()
                .find(|b| b.is_bisect_probe && matches!(b.status, BatchStatus::Forming))
                .map(|b| (b.id, b.pull_requests.clone()));
            let Some((probe, prs)) = next else {
                break;
            };
            assert!(probes < 14, "bisect must stay bounded");
            probes += 1;
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: probe,
                    revision: Revision(format!("probe-{probes}")),
                })
                .unwrap();
            if probe_fails(&prs) {
                engine.step(failed(probe)).unwrap();
                if prs.len() == 1 {
                    engine
                        .step(EngineEvent::TipValidationComplete {
                            batch: probe,
                            batch_failed: vec!["tests/t.py::t".into()],
                            tip_failed: tip_failed.clone(),
                        })
                        .unwrap();
                }
            } else {
                engine
                    .step(EngineEvent::BatchCiPassed { batch: probe })
                    .unwrap();
            }
        }
        probes
    }

    fn evicted(engine: &Engine) -> Vec<u64> {
        engine
            .snapshot()
            .queue
            .iter()
            .filter(|q| matches!(q.status, QueueItemStatus::Evicted { .. }))
            .map(|q| q.pr.0)
            .collect()
    }

    /// Answer every engine command like a host with a green target and `bad` as the only
    /// broken PR, until the engine goes quiet. Returns the engine for inspection.
    /// `tip_first`: answer a pending target run before pending CI results, so a PR can be
    /// evicted while another probe is still running (the live order).
    fn drive_host_ordered(
        engine: &mut Engine,
        commands: Vec<EngineCommand>,
        bad: u64,
        tip_first: bool,
    ) {
        drive_host_with(engine, commands, bad, tip_first, false)
    }

    /// `tip_unknown`: every target run gives no usable result.
    fn drive_host_with(
        engine: &mut Engine,
        commands: Vec<EngineCommand>,
        bad: u64,
        tip_first: bool,
        tip_unknown: bool,
    ) {
        let mut commands: std::collections::VecDeque<EngineCommand> =
            commands.into_iter().rev().collect();
        let mut steps = 0;
        let mut idle_ticks = 0;
        loop {
            let tip_at = commands
                .iter()
                .position(|c| matches!(c, EngineCommand::RunTipChecks { .. }));
            let next = match (tip_first, tip_at) {
                (true, Some(i)) => commands.remove(i),
                _ => commands.pop_front(),
            };
            let Some(cmd) = next else {
                // A host's formation timer fires while the queue is quiet.
                idle_ticks += 1;
                if idle_ticks > 3 {
                    break;
                }
                let step = engine
                    .step(EngineEvent::FormationDeadlineElapsed {
                        force_partial: true,
                    })
                    .unwrap();
                commands.extend(step.commands);
                continue;
            };
            idle_ticks = 0;
            steps += 1;
            assert!(steps < 2000, "host loop must end");
            let prs_of = |e: &Engine, batch: BatchId| {
                e.snapshot()
                    .batches
                    .iter()
                    .find(|b| b.id == batch)
                    .map(|b| b.pull_requests.clone())
                    .unwrap_or_default()
            };
            let events = match cmd {
                EngineCommand::StartBatch { batch, .. } => vec![EngineEvent::BatchRevisionReady {
                    batch,
                    revision: Revision(format!("rev-{}", batch.0)),
                }],
                EngineCommand::RunCi { batch, .. } => {
                    let prs = prs_of(engine, batch);
                    if prs.contains(&PullRequestId(bad)) {
                        // Like the live path: graph and log scores point at the bad PR.
                        let ids: Vec<u64> = prs.iter().map(|p| p.0).collect();
                        let scores: Vec<f64> = ids
                            .iter()
                            .map(|id| {
                                if *id == bad {
                                    0.8
                                } else {
                                    0.2 / ids.len() as f64
                                }
                            })
                            .collect();
                        let prior = (tip_first && ids.len() > 1).then(|| {
                            coalesce_attribution::CulpritBelief::with_scores(
                                &ids,
                                &scores,
                                coalesce_attribution::CulpritSupport::Solo,
                            )
                        });
                        vec![EngineEvent::BatchCiFailed {
                            batch,
                            reason: "tests/t.py::t".into(),
                            kind: CiFailureKind::Unknown,
                            culprit_belief: prior,
                            failure_evidence: None,
                        }]
                    } else {
                        vec![EngineEvent::BatchCiPassed { batch }]
                    }
                }
                EngineCommand::RunTipChecks { batch, .. } if tip_unknown => {
                    vec![EngineEvent::TipValidationUnknown {
                        batch,
                        reason: "cancelled".into(),
                    }]
                }
                EngineCommand::RunTipChecks { batch, .. } => {
                    vec![EngineEvent::TipValidationComplete {
                        batch,
                        batch_failed: vec!["tests/t.py::t".into()],
                        tip_failed: vec![],
                    }]
                }
                EngineCommand::LandTestedRevision { pull_requests, .. } => pull_requests
                    .into_iter()
                    .map(|pr| EngineEvent::MergeSucceeded { pr })
                    .collect(),
                _ => vec![],
            };
            for event in events {
                let step = engine.step(event).unwrap();
                commands.extend(step.commands);
            }
        }
    }

    #[test]
    fn after_the_bad_pr_is_evicted_the_rest_land() {
        for (bad, tip_first) in [1u64, 2, 4]
            .into_iter()
            .flat_map(|b| [(b, false), (b, true)])
        {
            let mut engine = Engine::new(EngineConfig::default());
            let mut commands = Vec::new();
            for pr in 1u64..=5 {
                let step = engine
                    .step(EngineEvent::Enqueue {
                        pr: PullRequestId(pr),
                        priority: 0,
                        integration_deferred: false,
                        prerequisites_met: true,
                        depends_on: vec![],
                        lane: String::new(),
                        arm_generation: 0,
                        max_batch_size_override: None,
                    })
                    .unwrap();
                commands.extend(step.commands);
            }
            commands.extend(
                engine
                    .step(EngineEvent::FlushBatchFormation)
                    .unwrap()
                    .commands,
            );
            commands.reverse();
            drive_host_ordered(&mut engine, commands, bad, tip_first);
            let status = |pr: u64| {
                engine
                    .snapshot()
                    .queue
                    .iter()
                    .find(|q| q.pr == PullRequestId(pr))
                    .map(|q| q.status.clone())
            };
            assert!(
                matches!(status(bad), Some(QueueItemStatus::Evicted { .. })),
                "bad {bad}: {:?}",
                status(bad)
            );
            for pr in (1u64..=5).filter(|p| *p != bad) {
                assert_eq!(
                    status(pr),
                    Some(QueueItemStatus::Merged),
                    "bad {bad}, tip_first {tip_first}, pr {pr}"
                );
            }
        }
    }

    #[test]
    fn unknown_target_result_evicts_nobody_and_the_rest_land() {
        let mut engine = Engine::new(EngineConfig::default());
        let mut commands = Vec::new();
        for pr in 1u64..=5 {
            let step = engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
            commands.extend(step.commands);
        }
        commands.extend(
            engine
                .step(EngineEvent::FlushBatchFormation)
                .unwrap()
                .commands,
        );
        drive_host_with(&mut engine, commands, 2, true, true);
        let status = |pr: u64| {
            engine
                .snapshot()
                .queue
                .iter()
                .find(|q| q.pr == PullRequestId(pr))
                .map(|q| q.status.clone())
        };
        assert_eq!(evicted(&engine), Vec::<u64>::new());
        assert_eq!(status(2), Some(QueueItemStatus::BisectHeld));
        for pr in [1u64, 3, 4, 5] {
            assert_eq!(status(pr), Some(QueueItemStatus::Merged), "pr {pr}");
        }
    }

    #[test]
    fn transitive_rejection_does_not_block_an_unrelated_landing() {
        let mut engine = Engine::new(EngineConfig::default());
        for number in 1..=4 {
            let depends_on = if matches!(number, 2 | 3) {
                vec![PullRequestId(number - 1)]
            } else {
                vec![]
            };
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(number),
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on,
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
        }
        engine
            .evict_confirmed_breaker(PullRequestId(1), "confirmed failure".into())
            .unwrap();
        engine.refresh_dependency_status();
        let queue = &engine.snapshot().queue;
        let leaf = queue
            .iter()
            .find(|item| item.pr == PullRequestId(3))
            .unwrap();
        let unrelated = queue
            .iter()
            .position(|item| item.pr == PullRequestId(4))
            .unwrap();
        assert_eq!(leaf.status, QueueItemStatus::WaitingForDependencies);
        assert!(Engine::dependency_waiter_not_blocking_land(
            leaf, queue, unrelated
        ));
    }

    #[test]
    fn a_passing_prerequisite_lands_without_rebuilding_the_failed_stack() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        let parent = PullRequestId(1);
        let child = PullRequestId(2);
        for (pr, depends_on) in [(parent, vec![]), (child, vec![parent])] {
            engine
                .step(EngineEvent::Enqueue {
                    pr,
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on,
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
        }
        let shared = engine.snapshot().batches[0].id;
        engine
            .abort_batch_stale(shared, "shared CI failure")
            .unwrap();
        let mut commands = Vec::new();
        engine.start_probe_batch(vec![child], &mut commands);
        let probe = engine.snapshot().batches.last().unwrap().id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: probe,
                revision: Revision("parent-probe".into()),
            })
            .unwrap();
        let result = engine
            .step(EngineEvent::BatchCiPassed { batch: probe })
            .unwrap();
        commands = result.commands;
        commands.extend(
            engine
                .step(EngineEvent::FlushBatchFormation)
                .unwrap()
                .commands,
        );
        let landing_batches: Vec<_> = commands
            .iter()
            .filter_map(|command| match command {
                EngineCommand::StartBatch { pull_requests, .. } => Some(pull_requests.as_slice()),
                _ => None,
            })
            .collect();
        assert_eq!(
            landing_batches,
            vec![&[parent][..]],
            "retesting the failed stack would restart the search"
        );
    }

    #[test]
    fn a_passing_prerequisite_is_not_reprobed_for_its_dependent() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        let parent = PullRequestId(1);
        let child = PullRequestId(2);
        for (pr, depends_on) in [(parent, vec![]), (child, vec![parent])] {
            engine
                .step(EngineEvent::Enqueue {
                    pr,
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on,
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
        }
        let shared = engine.snapshot().batches[0].id;
        engine
            .abort_batch_stale(shared, "shared CI failure")
            .unwrap();
        let mut commands = Vec::new();
        engine.start_probe_batch(vec![child], &mut commands);
        let probe = engine.snapshot().batches.last().unwrap().id;
        assert_eq!(engine.batch_pull_requests(probe), vec![parent]);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: probe,
                revision: Revision("parent-probe".into()),
            })
            .unwrap();
        commands.clear();
        engine.batch_passed(probe, &mut commands).unwrap();
        let before = engine.snapshot().batches.len();
        engine.start_probe_batch(vec![child], &mut commands);
        assert_eq!(
            engine.snapshot().batches.len(),
            before,
            "the passing prerequisite should proceed to landing rather than start another probe"
        );
        assert!(commands.is_empty());
        assert!(engine
            .snapshot()
            .queue
            .iter()
            .any(|item| item.pr == parent && item.status == QueueItemStatus::ReadyToMerge));
    }

    #[test]
    fn ranked_dependent_probes_the_prerequisite_and_waits_if_it_is_evicted() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 5,
            ..EngineConfig::default()
        });
        let prerequisite = PullRequestId(1);
        let dependent = PullRequestId(2);
        for (pr, depends_on) in [(prerequisite, vec![]), (dependent, vec![prerequisite])] {
            engine
                .step(EngineEvent::Enqueue {
                    pr,
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on,
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
        }
        let shared = engine.snapshot().batches[0].id;
        engine
            .abort_batch_stale(shared, "shared CI failure")
            .unwrap();
        let mut commands = Vec::new();
        engine.start_probe_batch(vec![dependent], &mut commands);
        assert!(matches!(
            commands.as_slice(),
            [EngineCommand::StartBatch { pull_requests, .. }] if pull_requests == &[prerequisite]
        ));
        assert_eq!(
            engine
                .evict_confirmed_breaker(prerequisite, "confirmed".into())
                .unwrap()
                .len(),
            1
        );
        let item = engine
            .snapshot()
            .queue
            .iter()
            .find(|q| q.pr == dependent)
            .unwrap();
        assert_eq!(item.status, QueueItemStatus::WaitingForDependencies);
    }

    #[test]
    fn bisect_replanning_does_not_requeue_a_pr_awaiting_target_validation() {
        let mut engine = Engine::new(EngineConfig::default());
        let breaker = PullRequestId(5);
        enqueue_two_parallel(breaker.0, &mut engine);
        let row = engine
            .inner
            .queue
            .iter_mut()
            .find(|row| row.pr == breaker)
            .unwrap();
        row.status = QueueItemStatus::BisectHeld;
        engine.inner.awaiting_target_run.insert(breaker);
        engine.inner.bisect_segments.push_back(vec![breaker]);

        engine.clear_bisect_segments();
        let mut commands = Vec::new();
        engine.start_probe_batch(vec![breaker], &mut commands);

        assert_eq!(
            engine.snapshot().queue[0].status,
            QueueItemStatus::BisectHeld
        );
        assert!(commands.is_empty(), "validation already owns the PR");
        assert!(engine.inner.bisect_segments.is_empty());
    }

    #[test]
    fn dependency_edits_keep_ci_running_until_the_result_can_be_validated() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let pr = PullRequestId(5);
        enqueue_two_parallel(pr.0, &mut engine);
        let batch = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: Revision("tested-tree".into()),
            })
            .unwrap();
        for dependency in [50, 51, 50] {
            let step = engine
                .step(EngineEvent::HostDependencyCycles {
                    cycles: vec![],
                    updated_dependencies: vec![(pr, vec![PullRequestId(dependency)])],
                })
                .unwrap();
            assert!(matches!(
                engine.snapshot().batches[0].status,
                BatchStatus::Testing { .. }
            ));
            assert!(!step.commands.iter().any(|command| matches!(command,
                EngineCommand::StartBatch { pull_requests, .. } if pull_requests.contains(&pr)
            )));
        }
        let step = engine.step(EngineEvent::BatchCiPassed { batch }).unwrap();
        assert!(!step
            .commands
            .iter()
            .any(|command| matches!(command, EngineCommand::LandTestedRevision { .. })));
        assert!(matches!(
            engine.snapshot().batches[0].status,
            BatchStatus::Failed { .. }
        ));
    }

    #[test]
    fn stale_target_validation_rechecks_only_the_target_and_then_holds() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let breaker = PullRequestId(5);
        enqueue_two_parallel(breaker.0, &mut engine);
        let batch = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: Revision("isolated".into()),
            })
            .unwrap();
        engine.retain_isolated_failure_confirmation(batch);
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: Revision("confirmation-target".into()),
                force: false,
            })
            .unwrap();
        assert!(matches!(
            engine.snapshot().batches[0].status,
            BatchStatus::Testing { .. }
        ));
        engine
            .step(EngineEvent::BatchCiFailed {
                batch,
                reason: "repeated isolated failure".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();

        for attempt in 1..=3 {
            let target = Revision(format!("new-target-{attempt}"));
            engine
                .step(EngineEvent::TargetBranchAdvanced {
                    revision: target.clone(),
                    force: false,
                })
                .unwrap();
            let step = engine
                .step(EngineEvent::TipValidationStale { batch })
                .unwrap();
            if attempt <= 2 {
                assert!(step.commands.iter().any(|command| matches!(
                    command,
                    EngineCommand::RunTipChecks { batch: id, base_revision }
                        if *id == batch && base_revision == &target
                )));
                assert!(engine.snapshot().awaiting_target_run.contains(&breaker));
            } else {
                assert!(step.commands.iter().any(|command| matches!(
                    command, EngineCommand::NotifyUser { pr, .. } if *pr == breaker
                )));
                assert!(engine.snapshot().target_validation_held.contains(&breaker));
            }
            assert!(!step.commands.iter().any(|command| matches!(
                command, EngineCommand::StartBatch { pull_requests, .. }
                    if pull_requests.contains(&breaker)
            )));
        }
        assert!(evicted(&engine).is_empty());
        assert!(engine.snapshot().awaiting_target_run.is_empty());
        assert!(engine
            .step(EngineEvent::TipValidationStale { batch })
            .unwrap()
            .commands
            .is_empty());
    }

    #[test]
    fn siblings_wait_to_land_until_isolated_target_validation_finishes() {
        for confirmed in [true, false] {
            let mut engine = Engine::new(EngineConfig {
                max_batch_size: 1,
                max_parallel_batches: 2,
                solo_unknown_tip_validation: true,
                ..EngineConfig::default()
            });
            enqueue_two_parallel(2, &mut engine);
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: BatchId(0),
                    revision: Revision("isolated-breaker".into()),
                })
                .unwrap();
            engine
                .step(EngineEvent::BatchCiFailed {
                    batch: BatchId(0),
                    reason: "repeated isolated failure".into(),
                    kind: CiFailureKind::Unknown,
                    culprit_belief: None,
                    failure_evidence: None,
                })
                .unwrap();
            assert!(engine
                .snapshot()
                .awaiting_target_run
                .contains(&PullRequestId(2)));
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(1),
                    priority: 1,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
            assert_eq!(engine.snapshot().queue[0].pr, PullRequestId(1));
            assert!(engine.snapshot().batches[1].speculative_base.is_empty());
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: BatchId(1),
                    revision: Revision("passing-sibling".into()),
                })
                .unwrap();
            let pass = engine
                .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
                .unwrap();
            assert!(!pass
                .commands
                .iter()
                .any(|command| matches!(command, EngineCommand::LandTestedRevision { .. })));
            let outcome = if confirmed {
                EngineEvent::TipValidationComplete {
                    batch: BatchId(0),
                    batch_failed: vec!["tests/test_example.py::test_check".into()],
                    tip_failed: vec![],
                }
            } else {
                EngineEvent::TipValidationUnknown {
                    batch: BatchId(0),
                    reason: "target validation expired".into(),
                }
            };
            let resolved = engine.step(outcome).unwrap();
            assert_eq!(evicted(&engine), if confirmed { vec![2] } else { vec![] });
            assert!(resolved.commands.iter().any(|command| matches!(command,
                EngineCommand::LandTestedRevision { pull_requests, .. } if pull_requests == &[PullRequestId(1)]
            )));
        }
    }

    #[test]
    fn new_batch_can_land_past_a_held_pr_only_while_target_is_healthy() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_parallel_batches: 2,
            ..EngineConfig::default()
        });
        enqueue_two_parallel(1, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("first".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(0),
                reason: "test failed".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::TipValidationUnknown {
                batch: BatchId(0),
                reason: "cancelled".into(),
            })
            .unwrap();

        let held = PullRequestId(1);
        assert!(engine.snapshot().held_until_target_moves.contains(&held));
        for event in [
            EngineEvent::HeldPullRequestUpdated { pr: held },
            EngineEvent::Dequeue {
                pr: held,
                reason: "closed".into(),
            },
        ] {
            let mut updated = Engine::from_snapshot(engine.snapshot().clone());
            updated.step(event.clone()).unwrap();
            let snapshot = updated.snapshot();
            assert!(!snapshot.held_until_target_moves.contains(&held));
            match event {
                EngineEvent::HeldPullRequestUpdated { .. } => {
                    assert_eq!(snapshot.queue[0].status, QueueItemStatus::Pending);
                }
                _ => assert!(matches!(
                    snapshot.queue[0].status,
                    QueueItemStatus::Evicted { .. }
                )),
            }
        }

        enqueue_two_parallel(2, &mut engine);
        assert!(engine.snapshot().batches[1].speculative_base.is_empty());
        let mut legacy_snapshot = engine.snapshot().clone();
        legacy_snapshot.batches[1].speculative_base.push(held);
        let mut legacy = Engine::from_snapshot(legacy_snapshot);
        legacy.step(EngineEvent::FlushBatchFormation).unwrap();
        assert!(matches!(
            legacy.snapshot().batches[1].status,
            BatchStatus::Failed { .. }
        ));
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(1),
                revision: Revision("second".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::TargetBranchHealth { red: true })
            .unwrap();
        let pass = engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
            .unwrap();
        assert!(pass
            .commands
            .iter()
            .all(|command| !matches!(command, EngineCommand::LandTestedRevision { .. })));
        let green = engine
            .step(EngineEvent::TargetBranchHealth { red: false })
            .unwrap();
        assert!(green.commands.iter().any(|command| matches!(command,
            EngineCommand::LandTestedRevision { pull_requests, .. } if pull_requests == &[PullRequestId(2)]
        )));
        assert!(engine.snapshot().held_until_target_moves.contains(&held));
    }

    #[test]
    fn flake_hold_survives_target_rechecks_and_releases_on_new_pr_head() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let pr = PullRequestId(1);
        enqueue_two_parallel(pr.0, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("pr-tree".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchFlakeHeld {
                batch: BatchId(0),
                reason: "test flaked again".into(),
            })
            .unwrap();
        engine.step(EngineEvent::TargetRecheckDue).unwrap();
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: Revision("new-tip".into()),
                force: false,
            })
            .unwrap();
        assert!(engine.snapshot().flake_held.contains(&pr));
        assert_eq!(
            engine.snapshot().queue[0].status,
            QueueItemStatus::BisectHeld
        );
        engine
            .step(EngineEvent::HeldPullRequestUpdated { pr })
            .unwrap();
        assert!(!engine.snapshot().flake_held.contains(&pr));
        assert_eq!(engine.snapshot().queue[0].status, QueueItemStatus::Pending);
    }

    #[test]
    fn red_target_evicts_nobody_and_waits_for_the_target_to_move() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 5,
            max_parallel_batches: 1,
            ..EngineConfig::default()
        });
        let probes = drive_bisect_of_five(&mut engine, |_| true, vec!["tests/t.py::t".into()]);
        assert!(probes >= 1);
        assert!(
            evicted(&engine).is_empty(),
            "evicted {:?}",
            evicted(&engine)
        );
        assert!(engine.snapshot().queue_halted);
        let held = |e: &Engine| {
            e.snapshot()
                .queue
                .iter()
                .filter(|q| matches!(q.status, QueueItemStatus::BisectHeld))
                .count()
        };
        engine
            .step(EngineEvent::TargetBranchHealth { red: false })
            .unwrap();
        assert!(
            held(&engine) >= 1,
            "same tip: the PR that ran alone stays held"
        );
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: Revision("tip-fixed".into()),
                force: false,
            })
            .unwrap();
        assert_eq!(held(&engine), 0, "target moved: retest");
    }

    /// Every batch and probe fails because the target itself is red; the host keeps
    /// reporting the target green (no data). Returns the number of CI and target runs.
    fn runs_on_a_red_target(n: u64, ticks: usize) -> (usize, usize) {
        let mut engine = Engine::new(EngineConfig::default());
        let mut commands: std::collections::VecDeque<EngineCommand> = Default::default();
        for pr in 1..=n {
            let step = engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .unwrap();
            commands.extend(step.commands);
        }
        let (mut ci, mut tip) = (0, 0);
        for _ in 0..ticks {
            for event in [
                EngineEvent::TargetBranchHealth { red: false },
                EngineEvent::FormationDeadlineElapsed {
                    force_partial: true,
                },
            ] {
                commands.extend(engine.step(event).unwrap().commands);
            }
            let mut guard = 0;
            while let Some(cmd) = commands.pop_front() {
                guard += 1;
                assert!(guard < 500);
                let events = match cmd {
                    EngineCommand::StartBatch { batch, .. } => {
                        vec![EngineEvent::BatchRevisionReady {
                            batch,
                            revision: Revision(format!("rev-{}", batch.0)),
                        }]
                    }
                    EngineCommand::RunCi { batch, .. } => {
                        ci += 1;
                        vec![EngineEvent::BatchCiFailed {
                            batch,
                            reason: "tests/t.py::t".into(),
                            kind: CiFailureKind::Unknown,
                            culprit_belief: None,
                            failure_evidence: None,
                        }]
                    }
                    EngineCommand::RunTipChecks { batch, .. } => {
                        tip += 1;
                        vec![EngineEvent::TipValidationComplete {
                            batch,
                            batch_failed: vec!["tests/t.py::t".into()],
                            tip_failed: vec!["tests/t.py::t".into()],
                        }]
                    }
                    _ => vec![],
                };
                for event in events {
                    commands.extend(engine.step(event).unwrap().commands);
                }
            }
        }
        assert!(evicted(&engine).is_empty(), "a red target evicts nobody");
        (ci, tip)
    }

    #[test]
    fn repeated_group_failure_holds_the_failed_pair_or_entire_group_within_budget() {
        for failing_pair in [None, Some([PullRequestId(4), PullRequestId(5)])] {
            let mut engine = Engine::new(EngineConfig::default());
            let probes = drive_bisect_of_five(
                &mut engine,
                |prs| prs.len() == 5 || failing_pair.as_ref().is_some_and(|pair| prs == pair),
                vec![],
            );
            let snapshot = engine.snapshot();
            let expected: BTreeSet<_> =
                failing_pair.map_or_else(|| (1..=5).map(PullRequestId).collect(), BTreeSet::from);
            assert_eq!(snapshot.interaction_held, expected);
            assert!(evicted(&engine).is_empty());
            assert!(
                probes <= 13,
                "at most two halves, the full retest and ten pair probes"
            );
            let recheck = engine.step(EngineEvent::TargetRecheckDue).unwrap();
            assert_eq!(recheck.snapshot.interaction_held, expected);
            assert!(recheck
                .commands
                .iter()
                .all(|command| !matches!(command, EngineCommand::NotifyUser { .. })));
        }
    }

    #[test]
    fn interaction_probes_prefer_the_pair_with_the_highest_initial_graph_scores() {
        let mut engine = Engine::new(EngineConfig::default());
        let prs: Vec<_> = (1..=5).map(PullRequestId).collect();
        engine.inner.bisect.start_session(
            prs.clone(),
            "group failed".into(),
            CiFailureKind::Unknown,
            coalesce_attribution::CulpritBelief::with_scores(
                &[1, 2, 3, 4, 5],
                &[0.02, 0.01, 0.30, 0.07, 0.60],
                coalesce_attribution::CulpritSupport::Solo,
            ),
        );
        engine.begin_interaction_investigation(&prs, "group retest failed".into(), &mut vec![]);
        let pairs = &engine
            .snapshot()
            .bisect
            .session
            .as_ref()
            .unwrap()
            .interaction
            .as_ref()
            .unwrap()
            .pairs;
        assert_eq!(pairs.len(), 10);
        assert_eq!(pairs.front(), Some(&[PullRequestId(3), PullRequestId(5)]));
        assert_eq!(pairs.back(), Some(&[PullRequestId(1), PullRequestId(2)]));
    }

    #[test]
    fn an_innocent_top_ranked_pr_does_not_stall_an_interaction_investigation() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 5,
            solo_unknown_tip_validation: true,
            ..EngineConfig::default()
        });
        for pr in 1..=5 {
            enqueue_two_parallel(pr, &mut engine);
        }
        let pair = [PullRequestId(1), PullRequestId(3)];
        let bunch = engine.snapshot().batches[0].id;
        let mut notices = 0;
        let mut landed = vec![];
        for _ in 0..18 {
            let Some((batch, prs)) = engine
                .snapshot()
                .batches
                .iter()
                .find(|row| matches!(row.status, BatchStatus::Forming))
                .map(|row| (row.id, row.pull_requests.clone()))
            else {
                break;
            };
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch,
                    revision: Revision(format!("batch-{}", batch.0)),
                })
                .unwrap();
            let event = if pair.iter().all(|pr| prs.contains(pr)) {
                EngineEvent::BatchCiFailed {
                    batch,
                    reason: "combined failure".into(),
                    kind: CiFailureKind::Unknown,
                    culprit_belief: (batch == bunch).then(|| {
                        coalesce_attribution::CulpritBelief::with_scores(
                            &[1, 2, 3, 4, 5],
                            &[0.025, 0.9, 0.025, 0.025, 0.025],
                            coalesce_attribution::CulpritSupport::Solo,
                        )
                    }),
                    failure_evidence: None,
                }
            } else {
                EngineEvent::BatchCiPassed { batch }
            };
            let step = engine.step(event).unwrap();
            for command in step.commands {
                match command {
                    EngineCommand::NotifyUser { .. } => notices += 1,
                    EngineCommand::LandTestedRevision { pull_requests, .. } => {
                        landed.extend(pull_requests)
                    }
                    EngineCommand::NotifyEvicted { pr, .. } => panic!("wrongly evicted {pr}"),
                    _ => {}
                }
            }
            engine.step(EngineEvent::FlushBatchFormation).unwrap();
        }
        assert_eq!(
            engine.snapshot().batches[1].pull_requests,
            [PullRequestId(2)]
        );
        assert_eq!(engine.snapshot().interaction_held, BTreeSet::from(pair));
        assert_eq!(notices, 1);
        assert_eq!(
            landed,
            [PullRequestId(2), PullRequestId(4), PullRequestId(5)]
        );
    }

    #[test]
    fn interaction_hold_emits_one_notice_without_evictions() {
        let mut engine = Engine::new(EngineConfig::default());
        let prs = [PullRequestId(1), PullRequestId(2)];
        for pr in prs {
            enqueue_two_parallel(pr.0, &mut engine);
        }
        let mut commands = Vec::new();
        engine.hold_interaction(&prs, "combined failure", &mut commands);
        engine.hold_interaction(&prs, "combined failure", &mut commands);
        assert!(matches!(
            commands.as_slice(),
            [EngineCommand::NotifyUser {
                pr: PullRequestId(1),
                ..
            }]
        ));
        assert_eq!(engine.snapshot().interaction_held, BTreeSet::from(prs));
    }

    #[test]
    fn a_red_target_costs_a_bounded_number_of_runs() {
        let (ci, tip) = runs_on_a_red_target(10, 20);
        assert!(tip <= 1, "one target run shows the target red, got {tip}");
        assert!(ci <= 8, "ci runs {ci}");
    }

    #[test]
    fn a_recheck_tries_held_prs_again_on_the_same_target() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 5,
            max_parallel_batches: 1,
            ..EngineConfig::default()
        });
        drive_bisect_of_five(&mut engine, |_| true, vec!["tests/t.py::t".into()]);
        assert!(!engine.snapshot().held_until_target_moves.is_empty());
        engine.step(EngineEvent::TargetRecheckDue).unwrap();
        let revision = engine.snapshot().target_head_revision.clone();
        engine
            .step(EngineEvent::TargetHealthChecked {
                revision: revision.clone(),
                passed: false,
            })
            .unwrap();
        assert!(engine.snapshot().queue_halted);
        assert!(!engine.snapshot().held_until_target_moves.is_empty());
        engine
            .step(EngineEvent::TargetHealthChecked {
                revision: Revision("stale".into()),
                passed: true,
            })
            .unwrap();
        assert!(engine.snapshot().queue_halted);
        engine
            .step(EngineEvent::TargetHealthChecked {
                revision,
                passed: true,
            })
            .unwrap();
        let snap = engine.snapshot();
        assert!(snap.held_until_target_moves.is_empty());
        assert!(!snap.queue_halted);
        assert!(snap
            .queue
            .iter()
            .all(|q| !matches!(q.status, QueueItemStatus::BisectHeld)));
    }

    #[test]
    fn one_flake_evicts_nobody_not_even_the_last_pr() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 5,
            max_parallel_batches: 1,
            ..EngineConfig::default()
        });
        drive_bisect_of_five(&mut engine, |_| false, vec![]);
        assert!(
            evicted(&engine).is_empty(),
            "evicted {:?}",
            evicted(&engine)
        );
    }

    #[test]
    fn misleading_prior_falls_back_to_halving_after_the_probe_budget() {
        let config = EngineConfig {
            max_batch_size: 6,
            max_parallel_batches: 1,
            ..EngineConfig::default()
        };
        let budget = config.attribution.max_ranked_probes;
        let mut engine = Engine::new(config);
        for pr in 1u64..=6 {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine.step(EngineEvent::FlushBatchFormation).unwrap();
        let first = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: first,
                revision: Revision("all".into()),
            })
            .unwrap();
        // The prior points away from the real culprit (PR 6).
        let prior = coalesce_attribution::CulpritBelief::with_scores(
            &[1, 2, 3, 4, 5, 6],
            &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.03125],
            coalesce_attribution::CulpritSupport::Solo,
        );
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: first,
                reason: "red".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: Some(prior),
                failure_evidence: None,
            })
            .unwrap();
        let mut probes = 0;
        loop {
            let pending = engine
                .snapshot()
                .batches
                .iter()
                .find(|b| b.is_bisect_probe && matches!(b.status, BatchStatus::Forming))
                .map(|b| (b.id, b.pull_requests.clone()));
            let Some((probe, prs)) = pending else {
                break;
            };
            assert!(probes < 12, "bisect must stay bounded");
            probes += 1;
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: probe,
                    revision: Revision(format!("probe-{probes}")),
                })
                .unwrap();
            let event = if prs.contains(&PullRequestId(6)) {
                EngineEvent::BatchCiFailed {
                    batch: probe,
                    reason: "red".into(),
                    kind: CiFailureKind::Unknown,
                    culprit_belief: None,
                    failure_evidence: None,
                }
            } else {
                EngineEvent::BatchCiPassed { batch: probe }
            };
            engine.step(event).unwrap();
            if prs == vec![PullRequestId(6)] {
                target_passes(&mut engine, probe);
            }
            if let Some(session) = &engine.snapshot().bisect.session {
                if session.ranked_probes >= budget {
                    assert!(session.belief.is_uniform(), "halving after the budget");
                }
            }
        }
        let evicted = engine
            .snapshot()
            .queue
            .iter()
            .find(|q| q.pr == PullRequestId(6))
            .is_some_and(|q| matches!(q.status, QueueItemStatus::Evicted { .. }));
        assert!(probes > budget as usize, "ran {probes} probes");
        assert!(evicted, "the real culprit is found after {probes} probes");
        assert!(probes <= budget as usize + 3, "{probes} probes");
    }

    #[test]
    fn pending_failure_then_bisect_isolates_bad_pr() {
        let config = EngineConfig {
            max_batch_size: 2,
            max_parallel_batches: 1,
            pending_failure_depth: 1,
            ..EngineConfig::default()
        };
        let mut engine = Engine::new(config);
        for pr in [1u64, 2, 3] {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("pr1+pr2".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(0),
                reason: "combined red".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        assert!(matches!(
            engine.snapshot().queue[0].status,
            QueueItemStatus::PendingFailure {
                hold_successors: 1,
                ..
            }
        ));
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(1),
                revision: Revision("pr3".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
            .unwrap();
        let batch_two_prs = engine
            .snapshot()
            .batches
            .iter()
            .find(|b| b.id == BatchId(2))
            .map(|b| b.pull_requests.clone())
            .unwrap_or_default();
        assert_eq!(
            batch_two_prs,
            vec![PullRequestId(1)],
            "probe batch {:?}",
            batch_two_prs
        );
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(2),
                revision: Revision("probe-pr1".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(2),
                reason: "pr1 broken".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        target_passes(&mut engine, BatchId(2));
        assert!(matches!(
            engine.snapshot().queue[0].status,
            QueueItemStatus::Evicted { .. }
        ));
    }

    #[test]
    fn reenqueue_without_new_arm_blocked() {
        let config = EngineConfig {
            max_batch_size: 1,
            block_reenqueue_without_new_arm: true,
            solo_unknown_tip_validation: false,
            ..EngineConfig::default()
        };
        let mut engine = Engine::new(config);
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(5),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 1,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("x".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(0),
                reason: "bad".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        target_passes(&mut engine, BatchId(0));
        let err = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(5),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 1,
                max_batch_size_override: None,
            })
            .expect_err("blocked");
        assert_eq!(err, EngineError::ReenqueueBlocked(PullRequestId(5)));
    }

    #[test]
    fn bisect_pass_cache_skips_duplicate_probe_start() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .inner
            .bisect
            .record_pass(&[PullRequestId(7), PullRequestId(8)]);
        let mut commands = Vec::new();
        engine.start_probe_batch(vec![PullRequestId(8), PullRequestId(7)], &mut commands);
        assert!(
            commands.is_empty(),
            "cached passing probe should not emit StartBatch"
        );
        assert_eq!(
            engine.snapshot().queue.len(),
            0,
            "no queue items required for cache short-circuit test"
        );
    }

    #[test]
    fn batch_pass_then_ci_ready_merges() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_ci_attempts: 1,
            ..EngineConfig::default()
        });
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(42),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("abc".into()),
            })
            .unwrap();
        let result = engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();

        assert!(matches!(
            result.snapshot.queue[0].status,
            QueueItemStatus::ReadyToLand { batch: BatchId(0) }
        ));
        assert!(result.commands.iter().any(|c| matches!(
            c,
            EngineCommand::LandTestedRevision {
                batch: BatchId(0),
                ..
            }
        )));
        assert_eq!(result.snapshot.land_merge_pending, vec![PullRequestId(42)]);
        engine
            .step(EngineEvent::MergeSucceeded {
                pr: PullRequestId(42),
            })
            .unwrap();
        assert!(engine.snapshot().land_merge_pending.is_empty());
        let again = engine.step(EngineEvent::ResumeQueue).unwrap();
        assert!(
            !again
                .commands
                .iter()
                .any(|c| matches!(c, EngineCommand::LandTestedRevision { .. })),
            "land command must not repeat"
        );
    }

    #[test]
    fn parallel_pass_does_not_land_before_earlier_batch() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 3,
            max_parallel_batches: 2,
            ..EngineConfig::default()
        });
        for pr in [1u64, 2, 3] {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("base+p1".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(1),
                revision: Revision("base+p1+p2".into()),
            })
            .unwrap();
        let batch1 = engine
            .snapshot()
            .batches
            .iter()
            .find(|b| !b.is_bisect_probe && b.id == BatchId(1))
            .unwrap();
        assert_eq!(batch1.pull_requests, vec![PullRequestId(2)]);
        assert_eq!(batch1.speculative_base, vec![PullRequestId(1)]);

        let pass_late = engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
            .unwrap();
        assert!(
            pass_late
                .commands
                .iter()
                .all(|c| !matches!(c, EngineCommand::LandTestedRevision { .. })),
            "later batch must not land while earlier still testing"
        );

        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(0),
                reason: "red".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        let pass_early = target_passes(&mut engine, BatchId(0));
        assert!(
            pass_early
                .commands
                .iter()
                .all(|c| !matches!(c, EngineCommand::LandTestedRevision { .. })),
            "failed earlier batch blocks landing passed parallel stack"
        );
    }

    fn enqueue_two_parallel(pr: u64, engine: &mut Engine) {
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(pr),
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

    #[test]
    fn parallel_enqueue_during_land_does_not_rebind_passed_prs() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_parallel_batches: 2,
            ..EngineConfig::default()
        });
        enqueue_two_parallel(1, &mut engine);
        enqueue_two_parallel(2, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("t+p1".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(1),
                revision: Revision("t+p1+p2".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
            .unwrap();
        assert!(
            engine
                .snapshot()
                .batches
                .iter()
                .find(|b| b.id == BatchId(0))
                .is_some_and(|b| b.land_dispatched),
            "batch 0 should have begun landing before another PR enqueues"
        );
        enqueue_two_parallel(3, &mut engine);
        let snap = engine.snapshot();
        assert!(matches!(
            snap.queue[0].status,
            QueueItemStatus::ReadyToLand { batch: BatchId(0) }
        ));
        assert!(matches!(
            snap.queue[1].status,
            QueueItemStatus::ReadyToLand { batch: BatchId(1) }
        ));
        assert!(matches!(
            snap.queue[2].status,
            QueueItemStatus::InBatch { batch: BatchId(2) }
        ));
        let batch2 = snap.batches.iter().find(|b| b.id == BatchId(2)).unwrap();
        assert_eq!(batch2.pull_requests, vec![PullRequestId(3)]);
        assert!(batch2.speculative_base.contains(&PullRequestId(1)));
        assert!(batch2.speculative_base.contains(&PullRequestId(2)));
    }

    #[test]
    fn parallel_evicted_base_invalidates_later_passed_batch() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_parallel_batches: 2,
            batch_failure_policy: BatchFailurePolicy::EvictAll,
            ..EngineConfig::default()
        });
        enqueue_two_parallel(1, &mut engine);
        enqueue_two_parallel(2, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("t+p1".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(1),
                revision: Revision("t+p1+p2".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(1) })
            .unwrap();
        let snap = engine.snapshot();
        assert!(matches!(snap.batches[1].status, BatchStatus::Passed { .. }));
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: BatchId(0),
                reason: "bad".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        let fail = target_passes(&mut engine, BatchId(0));
        let after = engine.snapshot();
        assert!(matches!(
            after.queue[0].status,
            QueueItemStatus::Evicted { .. }
        ));
        assert!(
            !matches!(
                after.queue[1].status,
                QueueItemStatus::ReadyToLand { batch: BatchId(1) }
            ),
            "invalidated batch must not remain landable"
        );
        assert!(
            fail.commands
                .iter()
                .all(|c| !matches!(c, EngineCommand::LandTestedRevision { .. })),
            "must not land batch whose speculative base included evicted PR"
        );
        assert!(matches!(
            after
                .batches
                .iter()
                .find(|b| b.id == BatchId(1))
                .unwrap()
                .status,
            BatchStatus::Failed { .. }
        ));
    }

    #[test]
    fn parallel_stack_failure_defers_until_base_batch_verdict() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            max_parallel_batches: 3,
            ..EngineConfig::default()
        });
        for pr in 1..=3u64 {
            enqueue_two_parallel(pr, &mut engine);
        }
        engine
            .step(EngineEvent::MergeSucceeded {
                pr: PullRequestId(1),
            })
            .unwrap();
        enqueue_two_parallel(3, &mut engine);
        for batch in 0..=2u32 {
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: BatchId(batch),
                    revision: Revision(format!("r{batch}")),
                })
                .unwrap();
        }
        let snap = engine.snapshot();
        let offender = snap
            .batches
            .iter()
            .find(|b| {
                b.pull_requests.contains(&PullRequestId(3))
                    && b.speculative_base.contains(&PullRequestId(2))
                    && matches!(b.status, BatchStatus::Testing { .. })
            })
            .expect("stack batch testing PR 3 on speculative base PR 2")
            .id;
        let base_batch = snap
            .batches
            .iter()
            .find(|b| {
                b.pull_requests == vec![PullRequestId(2)]
                    && matches!(b.status, BatchStatus::Testing { .. })
            })
            .map(|b| b.id)
            .expect("solo batch still testing bad PR 2");
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: offender,
                reason: "red stack".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        let after = engine.snapshot();
        assert!(
            !matches!(after.queue[2].status, QueueItemStatus::Evicted { .. }),
            "tail PR must not be evicted before base batch CI reports"
        );
        engine
            .step(EngineEvent::BatchCiFailed {
                batch: base_batch,
                reason: "red".into(),
                kind: CiFailureKind::Unknown,
                culprit_belief: None,
                failure_evidence: None,
            })
            .unwrap();
        target_passes(&mut engine, base_batch);
        assert!(matches!(
            engine.snapshot().queue[1].status,
            QueueItemStatus::Evicted { .. }
        ));
    }

    #[test]
    fn passed_batch_on_stale_target_cannot_land_until_retested() {
        let mut engine = Engine::new(EngineConfig::default());
        for pr in [1u64, 2] {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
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
        engine.inner.target_head_revision = Revision("base-v1".into());
        engine.inner.batches.push(Batch {
            id: BatchId(0),
            pull_requests: vec![PullRequestId(1)],
            speculative_base: Vec::new(),
            status: BatchStatus::Passed {
                revision: Revision("tree-a".into()),
            },
            formation_closed: true,
            is_bisect_probe: false,
            start_dispatched: true,
            land_dispatched: false,
            tested_base_revision: Some(Revision("base-v1".into())),
        });
        engine.inner.batches.push(Batch {
            id: BatchId(1),
            pull_requests: vec![PullRequestId(2)],
            speculative_base: Vec::new(),
            status: BatchStatus::Passed {
                revision: Revision("tree-b".into()),
            },
            formation_closed: true,
            is_bisect_probe: false,
            start_dispatched: true,
            land_dispatched: false,
            tested_base_revision: Some(Revision("base-v1".into())),
        });
        for pr in [1u64, 2] {
            if let Some(item) = engine.inner.queue.iter_mut().find(|q| q.pr.0 == pr) {
                item.status = QueueItemStatus::ReadyToLand {
                    batch: BatchId(pr as u32 - 1),
                };
            }
        }
        let step = engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: Revision("base-v2".into()),
                force: false,
            })
            .unwrap();
        assert!(
            step.commands
                .iter()
                .all(|c| !matches!(c, EngineCommand::LandTestedRevision { .. })),
            "stale passed batches must not emit land"
        );
        assert!(matches!(
            engine.snapshot().queue[1].status,
            QueueItemStatus::Pending
        ));
    }
}
