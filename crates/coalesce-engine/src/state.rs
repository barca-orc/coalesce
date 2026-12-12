use crate::deps::{
    batch_dependencies_satisfied, dependencies_ready_for_pending, transitive_dependents,
    would_create_cycle,
};
use crate::error::EngineError;
use crate::event::EngineEvent;
use crate::ids::{BatchId, PullRequestId};
use crate::machine::{
    resolve_batch_failure, BatchFailureAction, BatchFailurePolicy, CiFailureKind,
};
use crate::queue::{Batch, BatchStatus, QueueItem, QueueItemStatus};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Commands for the effect layer to execute after an engine step.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EngineCommand {
    StartBatch {
        batch: BatchId,
        pull_requests: Vec<PullRequestId>,
    },
    RunCi {
        batch: BatchId,
        revision: crate::ids::Revision,
    },
    MergePullRequest {
        pr: PullRequestId,
    },
    NotifyEvicted {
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
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_batch_size: 5,
            max_parallel_batches: 1,
            batch_failure_policy: BatchFailurePolicy::default(),
            max_ci_attempts: 1,
            max_consecutive_batch_failures: 0,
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
    ci_attempts: std::collections::BTreeMap<BatchId, u32>,
    consecutive_batch_failures: u32,
    pub land_frozen: bool,
    pub ci_available: bool,
    pub queue_halted: bool,
    next_batch_id: u32,
}

impl Default for EngineSnapshot {
    fn default() -> Self {
        Self {
            config: EngineConfig::default(),
            queue: Vec::new(),
            batches: Vec::new(),
            bisect_segments: VecDeque::new(),
            ci_attempts: std::collections::BTreeMap::new(),
            consecutive_batch_failures: 0,
            land_frozen: false,
            ci_available: true,
            queue_halted: false,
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

    pub fn step(&mut self, event: EngineEvent) -> Result<StepResult, EngineError> {
        let mut commands = Vec::new();
        let mut run_maybe_start_batch = true;

        match event {
            EngineEvent::Enqueue {
                pr,
                priority,
                integration_deferred,
                prerequisites_met,
                depends_on,
            } => self.enqueue(
                pr,
                priority,
                integration_deferred,
                prerequisites_met,
                depends_on,
            )?,
            EngineEvent::PrerequisitesMet { pr } => self.prerequisites_met(pr)?,
            EngineEvent::ResumeQueue => {
                self.inner.queue_halted = false;
                self.inner.consecutive_batch_failures = 0;
            }
            EngineEvent::SetLandFreeze { frozen } => self.inner.land_frozen = frozen,
            EngineEvent::SetCiAvailable { available } => self.inner.ci_available = available,
            EngineEvent::FlushBatchFormation | EngineEvent::FormationDeadlineElapsed => {
                self.flush_batch_formation(&mut commands)?;
            }
            EngineEvent::BatchTreeConflict {
                batch,
                drop_pr,
                reason: _,
            } => self.batch_tree_conflict(batch, drop_pr, &mut commands)?,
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
            EngineEvent::BatchRevisionReady { batch, revision } => {
                self.set_batch_testing(batch, revision.clone())?;
                commands.push(EngineCommand::RunCi { batch, revision });
            }
            EngineEvent::BatchCiPassed { batch } => {
                self.batch_passed(batch, &mut commands)?;
            }
            EngineEvent::BatchCiFailed {
                batch,
                reason,
                kind,
            } => {
                self.batch_failed(batch, reason, kind, &mut commands)?;
                run_maybe_start_batch =
                    self.inner.bisect_segments.is_empty() && self.forming_batch_id().is_none();
            }
            EngineEvent::MergeSucceeded { pr } => self.mark_merged(pr)?,
            EngineEvent::MergeFailed { pr, reason } => {
                self.evict(pr, reason)?;
            }
            EngineEvent::TargetBranchAdvanced { .. } => {
                self.invalidate_testing_batches();
            }
        }

        if run_maybe_start_batch {
            self.maybe_start_batch(&mut commands);
        }

        Ok(StepResult {
            snapshot: self.inner.clone(),
            commands,
        })
    }

    fn enqueue(
        &mut self,
        pr: PullRequestId,
        priority: u32,
        integration_deferred: bool,
        prerequisites_met: bool,
        depends_on: Vec<PullRequestId>,
    ) -> Result<(), EngineError> {
        if self.inner.queue.iter().any(|q| q.pr == pr) {
            return Ok(());
        }
        if would_create_cycle(&self.inner.queue, pr, &depends_on) {
            return Err(EngineError::InvalidTransition(
                "depends_on would create a cycle".into(),
            ));
        }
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
                    | QueueItemStatus::ReadyToMerge
                    | QueueItemStatus::BisectHeld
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
        let testing_ids: Vec<BatchId> = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }))
            .map(|b| b.id)
            .collect();

        for batch_id in testing_ids {
            let prs = self.batch_pull_requests(batch_id);
            if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
                batch.status = BatchStatus::Failed {
                    reason: "target branch advanced".into(),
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
        if self
            .inner
            .queue
            .iter()
            .all(|q| q.pr != pr)
        {
            return Err(EngineError::UnknownPullRequest(pr));
        }

        let mut evictions = Vec::new();
        let mut pending: Vec<(PullRequestId, String)> = vec![(pr, reason)];
        while let Some((target, target_reason)) = pending.pop() {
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

            let dependents = transitive_dependents(&self.inner.queue, target);
            for dependent in dependents {
                if self.inner.queue.iter().any(|q| {
                    q.pr == dependent
                        && !matches!(
                            q.status,
                            QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                        )
                }) {
                    pending.push((
                        dependent,
                        format!("depends on evicted pull request {}", target.0),
                    ));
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
        let prs: Vec<_> = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            b.status = BatchStatus::Passed;
            b.pull_requests.clone()
        };
        self.inner.ci_attempts.remove(&batch);
        for pr in prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::ReadyToMerge;
            }
        }
        self.record_batch_success();
        self.continue_bisect_queue(commands);
        Ok(())
    }

    fn batch_failed(
        &mut self,
        batch: BatchId,
        reason: String,
        mut kind: CiFailureKind,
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

        if kind == CiFailureKind::Transient && self.inner.ci_available {
            if let Some(revision) = revision {
                let attempt = self.inner.ci_attempts.entry(batch).or_insert(0);
                *attempt += 1;
                if *attempt < self.inner.config.max_ci_attempts {
                    commands.push(EngineCommand::RunCi { batch, revision });
                    return Ok(());
                }
            }
            kind = CiFailureKind::Unknown;
        }

        let prs: Vec<_> = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            b.status = BatchStatus::Failed {
                reason: reason.clone(),
            };
            b.pull_requests.clone()
        };
        self.inner.ci_attempts.remove(&batch);

        match resolve_batch_failure(&prs, &reason, kind, self.inner.config.batch_failure_policy) {
            BatchFailureAction::Evict(evictions) => {
                let any = !evictions.is_empty();
                for (pr, eviction_reason) in evictions {
                    for (evicted_pr, cascade_reason) in self.evict(pr, eviction_reason.clone())?
                    {
                        commands.push(EngineCommand::NotifyEvicted {
                            pr: evicted_pr,
                            reason: cascade_reason,
                        });
                    }
                }
                self.record_batch_failure_outcome(any);
                self.continue_bisect_queue(commands);
            }
            BatchFailureAction::FavorHead { head, evictions } => {
                let evicted_any = !evictions.is_empty();
                if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == head) {
                    item.status = QueueItemStatus::Pending;
                }
                for (pr, eviction_reason) in evictions {
                    for (evicted_pr, cascade_reason) in self.evict(pr, eviction_reason.clone())?
                    {
                        commands.push(EngineCommand::NotifyEvicted {
                            pr: evicted_pr,
                            reason: cascade_reason,
                        });
                    }
                }
                self.record_batch_failure_outcome(evicted_any);
            }
            BatchFailureAction::Bisect { probe, defer } => {
                for segment in &defer {
                    for pr in segment {
                        if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                            item.status = QueueItemStatus::BisectHeld;
                        }
                    }
                    self.inner.bisect_segments.push_back(segment.clone());
                }
                self.start_probe_batch(probe, commands);
            }
        }

        Ok(())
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

    fn testing_batch_count(&self) -> usize {
        self.inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }))
            .count()
    }

    fn start_probe_batch(
        &mut self,
        pull_requests: Vec<PullRequestId>,
        commands: &mut Vec<EngineCommand>,
    ) {
        if pull_requests.is_empty()
            || self.inner.queue_halted
            || !self.inner.ci_available
        {
            if !pull_requests.is_empty()
                && (self.inner.queue_halted || !self.inner.ci_available)
            {
                self.inner.bisect_segments.push_front(pull_requests);
            }
            return;
        }
        if self.testing_batch_count() >= self.inner.config.max_parallel_batches {
            self.inner.bisect_segments.push_front(pull_requests);
            return;
        }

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
            status: BatchStatus::Forming,
            formation_closed: false,
        });

        self.emit_start_batch(batch_id, pull_requests, commands);
    }

    fn mark_merged(&mut self, pr: PullRequestId) -> Result<(), EngineError> {
        let item = self
            .inner
            .queue
            .iter_mut()
            .find(|q| q.pr == pr)
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        item.status = QueueItemStatus::Merged;
        self.refresh_dependency_status();
        Ok(())
    }

    /// Remove a PR from a forming batch after VCS could not build the combined tree.
    fn batch_tree_conflict(
        &mut self,
        batch: BatchId,
        drop_pr: PullRequestId,
        commands: &mut Vec<EngineCommand>,
    ) -> Result<(), EngineError> {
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

        if remaining.is_empty() {
            self.inner.batches.retain(|b| b.id != batch);
        } else {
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
        let capacity = self.inner.config.max_batch_size;
        loop {
            let current_len = self
                .inner
                .batches
                .iter()
                .find(|b| b.id == batch_id)
                .map(|b| b.pull_requests.len())
                .unwrap_or(0);
            if current_len >= capacity {
                break;
            }
            let batch_prs = self.batch_pull_requests(batch_id);
            let Some(pr) = self
                .inner
                .queue
                .iter()
                .find(|q| {
                    matches!(
                        q.status,
                        QueueItemStatus::Pending | QueueItemStatus::BisectHeld
                    ) && batch_dependencies_satisfied(q.pr, &batch_prs, &self.inner.queue)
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
        if let Some(batch) = self.inner.batches.iter_mut().find(|b| b.id == batch_id) {
            batch.formation_closed = true;
            batch.pull_requests = pull_requests.clone();
        }
        commands.push(EngineCommand::StartBatch {
            batch: batch_id,
            pull_requests,
        });
    }

    fn maybe_start_batch(&mut self, commands: &mut Vec<EngineCommand>) {
        if self.inner.queue_halted || !self.inner.ci_available {
            return;
        }
        if self.forming_batch_id().is_some() {
            self.fill_forming_batch();
            if let Some(batch_id) = self.forming_batch_id() {
                let pull_requests = self.batch_pull_requests(batch_id);
                if pull_requests.len() >= self.inner.config.max_batch_size {
                    self.emit_start_batch(batch_id, pull_requests, commands);
                }
            }
            return;
        }

        let testing = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Testing { .. }))
            .count();
        if testing >= self.inner.config.max_parallel_batches {
            return;
        }

        let pending: Vec<_> = self
            .inner
            .queue
            .iter()
            .filter(|q| {
                matches!(q.status, QueueItemStatus::Pending | QueueItemStatus::BisectHeld)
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

        if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
            item.status = QueueItemStatus::InBatch { batch: batch_id };
        }

        self.inner.batches.push(Batch {
            id: batch_id,
            pull_requests: vec![pr],
            status: BatchStatus::Forming,
            formation_closed: false,
        });

        self.fill_forming_batch();
        if let Some(batch_id) = self.forming_batch_id() {
            let pull_requests = self.batch_pull_requests(batch_id);
            if pull_requests.len() >= self.inner.config.max_batch_size {
                self.emit_start_batch(batch_id, pull_requests, commands);
            }
        }

        if !self.inner.land_frozen {
            for pr in self
                .inner
                .queue
                .iter()
                .filter(|q| q.status == QueueItemStatus::ReadyToMerge)
                .map(|q| q.pr)
                .collect::<Vec<_>>()
            {
                commands.push(EngineCommand::MergePullRequest { pr });
            }
        }
    }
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
        });

        let result = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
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
            })
            .unwrap();
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(2),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
            })
            .unwrap();
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(99),
                priority: 100,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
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
            })
            .unwrap();
        let err = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(2),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![PullRequestId(1)],
            })
            .expect_err("cycle");
        assert_eq!(
            err,
            EngineError::InvalidTransition("depends_on would create a cycle".into())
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

        assert_eq!(
            result.snapshot.queue[0].status,
            QueueItemStatus::ReadyToMerge
        );
    }
}
